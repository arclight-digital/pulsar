//! Per-user local TLS certificate for `cdn.discordapp.com` and
//! `media.discordapp.net`, pinned strictly in Discord via Chromium's
//! `--ignore-certificate-errors-spki-list`. Nothing is added to the system CA
//! trust store.

use base64::Engine;
use openssl::asn1::Asn1Time;
use openssl::bn::{BigNum, MsbOption};
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::{PKey, Private};
use openssl::ssl::{AlpnError, SslAcceptor, SslMethod};
use openssl::x509::extension::{BasicConstraints, ExtendedKeyUsage, KeyUsage, SubjectAlternativeName};
use openssl::x509::{X509NameBuilder, X509};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

pub const ALLOWED_HOSTS: &[&str] = &["cdn.discordapp.com", "media.discordapp.net"];

pub struct LocalIdentity {
    pub cert: X509,
    pub key: PKey<Private>,
    pub spki_sha256_b64: String,
}

impl LocalIdentity {
    /// Load an existing valid cert/key pair from `state_dir`, or generate and
    /// persist a new one (0600 key permissions).
    pub fn load_or_create(state_dir: &Path) -> Result<Self, String> {
        fs::create_dir_all(state_dir)
            .map_err(|e| format!("create {}: {e}", state_dir.display()))?;
        let _ = fs::set_permissions(state_dir, fs::Permissions::from_mode(0o700));

        let cert_path = state_dir.join("cert.pem");
        let key_path = state_dir.join("key.pem");

        if let Ok(id) = Self::load(&cert_path, &key_path) {
            return Ok(id);
        }

        let id = Self::generate()?;
        id.save(&cert_path, &key_path)?;
        Ok(id)
    }

    pub fn generate() -> Result<Self, String> {
        let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1)
            .map_err(|e| format!("ec group: {e}"))?;
        let ec_key = EcKey::generate(&group).map_err(|e| format!("ec key: {e}"))?;
        let key = PKey::from_ec_key(ec_key).map_err(|e| format!("pkey: {e}"))?;

        let mut name = X509NameBuilder::new().map_err(|e| format!("x509 name: {e}"))?;
        name.append_entry_by_text("CN", "pulsar-discord-media")
            .map_err(|e| format!("x509 cn: {e}"))?;
        let name = name.build();

        let mut serial_bn = BigNum::new().map_err(|e| format!("serial bn: {e}"))?;
        serial_bn
            .rand(128, MsbOption::MAYBE_ZERO, false)
            .map_err(|e| format!("serial rand: {e}"))?;
        let serial = serial_bn.to_asn1_integer().map_err(|e| format!("serial asn1: {e}"))?;

        let mut builder = X509::builder().map_err(|e| format!("x509 builder: {e}"))?;
        builder.set_version(2).map_err(|e| format!("x509 ver: {e}"))?;
        builder.set_serial_number(&serial).map_err(|e| format!("x509 serial: {e}"))?;
        builder.set_subject_name(&name).map_err(|e| format!("x509 subject: {e}"))?;
        builder.set_issuer_name(&name).map_err(|e| format!("x509 issuer: {e}"))?;
        builder.set_pubkey(&key).map_err(|e| format!("x509 pubkey: {e}"))?;

        let not_before = Asn1Time::days_from_now(0).map_err(|e| format!("not_before: {e}"))?;
        let not_after = Asn1Time::days_from_now(3650).map_err(|e| format!("not_after: {e}"))?;
        builder.set_not_before(&not_before).map_err(|e| format!("set not_before: {e}"))?;
        builder.set_not_after(&not_after).map_err(|e| format!("set not_after: {e}"))?;

        let bc = BasicConstraints::new().build().map_err(|e| format!("bc: {e}"))?;
        builder.append_extension(bc).map_err(|e| format!("append bc: {e}"))?;

        let ku = KeyUsage::new()
            .digital_signature()
            .key_encipherment()
            .build()
            .map_err(|e| format!("ku: {e}"))?;
        builder.append_extension(ku).map_err(|e| format!("append ku: {e}"))?;

        let eku = ExtendedKeyUsage::new()
            .server_auth()
            .build()
            .map_err(|e| format!("eku: {e}"))?;
        builder.append_extension(eku).map_err(|e| format!("append eku: {e}"))?;

        let mut san = SubjectAlternativeName::new();
        for host in ALLOWED_HOSTS {
            san.dns(host);
        }
        let san_ext = san
            .build(&builder.x509v3_context(None, None))
            .map_err(|e| format!("san: {e}"))?;
        builder.append_extension(san_ext).map_err(|e| format!("append san: {e}"))?;

        builder
            .sign(&key, MessageDigest::sha256())
            .map_err(|e| format!("x509 sign: {e}"))?;
        let cert = builder.build();
        let spki_sha256_b64 = compute_spki_pin(&key)?;

        Ok(Self {
            cert,
            key,
            spki_sha256_b64,
        })
    }

    fn load(cert_path: &Path, key_path: &Path) -> Result<Self, String> {
        let cert_pem = fs::read(cert_path).map_err(|e| format!("read cert: {e}"))?;
        let key_pem = fs::read(key_path).map_err(|e| format!("read key: {e}"))?;
        let cert = X509::from_pem(&cert_pem).map_err(|e| format!("parse cert: {e}"))?;
        let key = PKey::private_key_from_pem(&key_pem).map_err(|e| format!("parse key: {e}"))?;

        // Regenerate if expired or within 30 days of expiry.
        let threshold = Asn1Time::days_from_now(30).map_err(|e| format!("time: {e}"))?;
        if cert.not_after() <= threshold.as_ref() {
            return Err("certificate expiring soon".into());
        }

        // Verify the cert's SAN still covers every allowed host.
        let sans: Vec<String> = cert
            .subject_alt_names()
            .map(|list| list.iter().filter_map(|g| g.dnsname().map(String::from)).collect())
            .unwrap_or_default();
        for host in ALLOWED_HOSTS {
            if !sans.iter().any(|s| s == host) {
                return Err(format!("certificate missing SAN {host}"));
            }
        }

        let spki_sha256_b64 = compute_spki_pin(&key)?;
        Ok(Self {
            cert,
            key,
            spki_sha256_b64,
        })
    }

    fn save(&self, cert_path: &Path, key_path: &Path) -> Result<(), String> {
        let cert_pem = self.cert.to_pem().map_err(|e| format!("cert to_pem: {e}"))?;
        let key_pem = self
            .key
            .private_key_to_pem_pkcs8()
            .map_err(|e| format!("key to_pem: {e}"))?;

        let key_tmp = key_path.with_extension("pem.tmp");
        {
            let mut f = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&key_tmp)
                .map_err(|e| format!("open {}: {e}", key_tmp.display()))?;
            f.write_all(&key_pem).map_err(|e| format!("write key: {e}"))?;
        }
        fs::rename(&key_tmp, key_path).map_err(|e| format!("rename key: {e}"))?;

        let cert_tmp = cert_path.with_extension("pem.tmp");
        {
            let mut f = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o644)
                .open(&cert_tmp)
                .map_err(|e| format!("open {}: {e}", cert_tmp.display()))?;
            f.write_all(&cert_pem).map_err(|e| format!("write cert: {e}"))?;
        }
        fs::rename(&cert_tmp, cert_path).map_err(|e| format!("rename cert: {e}"))?;
        Ok(())
    }

    pub fn build_acceptor(&self) -> Result<SslAcceptor, String> {
        let mut builder = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls_server())
            .map_err(|e| format!("ssl acceptor: {e}"))?;
        builder
            .set_private_key(&self.key)
            .map_err(|e| format!("set private key: {e}"))?;
        builder
            .set_certificate(&self.cert)
            .map_err(|e| format!("set cert: {e}"))?;
        builder
            .check_private_key()
            .map_err(|e| format!("check private key: {e}"))?;

        // Select http/1.1 when offered via ALPN so Chromium speaks HTTP/1.1
        // over the intercepted CDN tunnel instead of HTTP/2.
        builder.set_alpn_select_callback(|_, client| {
            let mut i = 0;
            while i < client.len() {
                let len = client[i] as usize;
                i += 1;
                if i + len > client.len() {
                    break;
                }
                if &client[i..i + len] == b"http/1.1" {
                    return Ok(&client[i..i + len]);
                }
                i += len;
            }
            Err(AlpnError::NOACK)
        });

        Ok(builder.build())
    }
}

pub fn compute_spki_pin(key: &PKey<Private>) -> Result<String, String> {
    let der = key
        .public_key_to_der()
        .map_err(|e| format!("public_key_to_der: {e}"))?;
    let digest = Sha256::digest(&der);
    Ok(base64::engine::general_purpose::STANDARD.encode(digest))
}

pub fn is_allowed_host(host: &str) -> bool {
    ALLOWED_HOSTS.iter().any(|h| h.eq_ignore_ascii_case(host))
}
