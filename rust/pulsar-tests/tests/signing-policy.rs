//! tests/signing-policy.bats, in Rust: image signature verification, staged
//! ahead of enforcement.
//!
//! The image ships the key its updates will be signed with and says where the
//! signatures live, but does not yet require them: a policy that demanded a
//! signature before any image carried one would make every host refuse its
//! next update. These hold the staged half in place until the enforcing half
//! (policy.json, and the ostree-image-signed transport) lands.

#[path = "common/release.rs"]
mod release;
use release::*;

/// The image build runs these with rust/ alone (`COPY rust/`): no checkout,
/// so nothing of the image's to compare.
fn have_checkout() -> bool {
    let have = repo().join("system_files").is_dir();
    if !have {
        pulsar_tests::skip("needs the checkout, not rust/ alone");
    }
    have
}

#[test]
fn the_shipped_verification_key_is_the_key_releases_are_signed_with() {
    if !have_checkout() {
        return;
    }
    // Two copies of one key: keys/cosign.pub is what build-iso.sh verifies the
    // ISO against and what the site publishes. A rotation that updated one
    // would leave hosts trusting a key nothing signs with.
    let a = std::fs::read(repo().join("keys/cosign.pub")).unwrap();
    let b = std::fs::read(repo().join("system_files/etc/pki/containers/pulsar.pub")).unwrap();
    assert!(a == b, "keys/cosign.pub and system_files/etc/pki/containers/pulsar.pub differ");
}

#[test]
fn signatures_are_looked_for_as_sigstore_attachments_on_pulsar_s_registry() {
    if !have_checkout() {
        return;
    }
    let f = rp("system_files/etc/containers/registries.d/pulsar.yaml");
    // each line without its comment and trailing space, the blank ones left out
    let lines: Vec<String> = read(&f)
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim_end().to_string())
        .filter(|l| !l.trim().is_empty())
        .collect();
    let want = ["docker:", "  ghcr.io/arclight-digital:", "    use-sigstore-attachments: true"];
    assert_eq!(lines, want, "{lines:?}");
}

#[test]
fn no_policy_json_yet_hosts_enforce_no_signature_though_images_are_signed() {
    // Images have been signed since 2026-09-28. What enforces no signature is
    // the host: it has no policy.json, so a host pulls an image whether or not
    // it is signed. Remove this test in the same change that ships the policy,
    // and only once every image under ghcr.io/arclight-digital is signed.
    if !have_checkout() {
        return;
    }
    assert!(!exists(&rp("system_files/etc/containers/policy.json")));
}
