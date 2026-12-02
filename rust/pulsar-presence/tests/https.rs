//! https as the original had it from Python's ssl: OpenSSL, verifying the
//! server against the system's store (OpenSSL's default paths, which
//! SSL_CERT_FILE names in place of the system bundle). A server on
//! 127.0.0.1 with a certificate made here: refused while nothing trusts it,
//! read once the store is that certificate.

mod common;

use common::{response, FakeDiscord, Fixture, Mode, DB};
use openssl::asn1::Asn1Time;
use openssl::bn::BigNum;
use openssl::hash::MessageDigest;
use openssl::pkey::PKey;
use openssl::rsa::Rsa;
use openssl::x509::extension::SubjectAlternativeName;
use openssl::x509::{X509NameBuilder, X509};
use std::io::Write;
use std::sync::Arc;

/// A key and a self-signed certificate for 127.0.0.1, as PEM.
fn certificate() -> (Vec<u8>, Vec<u8>) {
    let key = PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_text("CN", "127.0.0.1").unwrap();
    let name = name.build();
    let mut b = X509::builder().unwrap();
    b.set_version(2).unwrap();
    b.set_serial_number(&BigNum::from_u32(1).unwrap().to_asn1_integer().unwrap()).unwrap();
    b.set_subject_name(&name).unwrap();
    b.set_issuer_name(&name).unwrap();
    b.set_pubkey(&key).unwrap();
    b.set_not_before(&Asn1Time::days_from_now(0).unwrap()).unwrap();
    b.set_not_after(&Asn1Time::days_from_now(1).unwrap()).unwrap();
    let san = SubjectAlternativeName::new().ip("127.0.0.1").build(&b.x509v3_context(None, None)).unwrap();
    b.append_extension(san).unwrap();
    b.sign(&key, MessageDigest::sha256()).unwrap();
    (b.build().to_pem().unwrap(), key.private_key_to_pem_pkcs8().unwrap())
}

/// A TLS server on 127.0.0.1 answering every request with `reply`; its port.
fn serve(cert: &[u8], key: &[u8], reply: Vec<u8>) -> u16 {
    let acceptor = Arc::new(native_tls::TlsAcceptor::new(native_tls::Identity::from_pkcs8(cert, key).unwrap()).unwrap());
    let srv = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = srv.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for c in srv.incoming().flatten() {
            let (acceptor, reply) = (acceptor.clone(), reply.clone());
            std::thread::spawn(move || {
                // a client that refuses the certificate ends the handshake
                if let Ok(mut s) = acceptor.accept(c) {
                    common::read_head(&mut s);
                    let _ = s.write_all(&reply);
                    let _ = s.shutdown();
                }
            });
        }
    });
    port
}

#[test]
fn https_is_verified_against_the_systems_store() {
    let f = Fixture::new("https");
    let _d = FakeDiscord::start(&f.sock(), Mode::Ok);
    f.proc(10, 100, &["/steam/reaper", "SteamLaunch", "AppId=495420", "--", "x"]);
    let (cert, key) = certificate();
    let port = serve(&cert, &key, response("200 OK", DB.as_bytes()));
    let url = format!("https://127.0.0.1:{port}/api/v9/applications/detectable");
    // nothing trusts it: refused, said, nothing written (an empty store, so
    // the test doesn't depend on the system bundle the container has)
    let empty = f.dir.join("empty.pem");
    std::fs::write(&empty, "").unwrap();
    let (rc, out) = f.run_with(&["--once"], &url, &[("SSL_CERT_FILE", empty.to_str().unwrap())]);
    assert_eq!(rc, 0, "{out}");
    // what the image's python3 said, against this same server
    assert_eq!(
        out,
        "pulsar-presence: can't fetch Discord's game list: <urlopen error [SSL: CERTIFICATE_VERIFY_FAILED] certificate verify failed: self-signed certificate (_ssl.c:1147)>\n"
    );
    assert!(!f.index().exists());
    // the store is that certificate: read, and the game shown
    let store = f.dir.join("store.pem");
    std::fs::write(&store, &cert).unwrap();
    let (rc, out) = f.run_with(&["--once"], &url, &[("SSL_CERT_FILE", store.to_str().unwrap())]);
    assert_eq!(rc, 0, "{out}");
    assert_eq!(out, "pulsar-presence: playing State of Decay 2 (pid 10)\n");
    assert!(f.index().exists());
}
