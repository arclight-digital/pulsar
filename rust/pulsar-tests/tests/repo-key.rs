//! tests/repo-key.bats, in Rust: scripts/repo-key.sh, rust/pulsar-release's
//! repo-key, which the image build runs for each third-party repository's
//! signing key (the mise, NVIDIA container toolkit and kernel-cachyos-addons
//! COPR repos): the key must be the pinned one ALONE.

#[path = "common/release.rs"]
mod release;
use release::*;

struct S {
    t: T,
    key: String,
    right: String,
    dir: String,
}

fn setup() -> Option<S> {
    if !need_release() {
        return None;
    }
    if host_tool("gpg").is_none() {
        pulsar_tests::skip("needs gpg");
        return None;
    }
    if host_tool("curl").is_none() {
        pulsar_tests::skip("needs curl");
        return None;
    }
    // curl reads only the file:// URLs below
    let mut t = T::new(&["gpg", "gpg-agent", "curl", "awk"]);
    let gnupg = t.p("gnupg");
    std::fs::create_dir(&gnupg).unwrap();
    std::fs::set_permissions(&gnupg, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    t.setenv("GNUPGHOME", &gnupg);
    let dir = t.p("rpm-gpg");
    t.setenv("REPO_KEY_DIR", &dir);
    t.setenv("REPO_KEY_RETRY_S", "0");
    // rpm stands in: what it was asked to import
    t.stub("rpm", &format!("#!/bin/sh\necho \"$*\" >> \"{}/rpm.log\"\n", t.d()));
    for who in ["right", "other"] {
        t.sh(&format!(
            "gpg --batch --pinentry-mode loopback --passphrase '' --quick-gen-key '{who} <{who}@example.test>' ed25519 sign never 2>/dev/null
             gpg --batch --armor --export '{who}@example.test' > '{}/{who}.asc'",
            t.d()
        ));
    }
    let right = t.sh("gpg --batch --with-colons --fingerprint right@example.test | awk -F: '$1 == \"fpr\" { print $10; exit }'");
    t.sh(&format!("cd '{0}' && cat right.asc other.asc > bundle.asc", t.d()));
    Some(S { key: rp("scripts/repo-key.sh"), right, dir, t })
}

#[test]
fn the_pinned_key_alone_is_installed_and_imported_and_its_path_printed() {
    let Some(S { t, key, right, dir }) = setup() else { return };
    let o = t.run("bash", &[&key, &format!("file://{}/right.asc", t.d()), &right, "mise"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(o.output, format!("{dir}/RPM-GPG-KEY-mise"));
    assert_eq!(std::fs::read(t.p("right.asc")).unwrap(), std::fs::read(format!("{dir}/RPM-GPG-KEY-mise")).unwrap());
    let log = read(&t.p("rpm.log"));
    assert!(log.lines().any(|l| l == format!("--import {dir}/RPM-GPG-KEY-mise")), "{log}");
}

#[test]
fn a_bundle_with_another_key_beside_the_pinned_one_or_another_key_is_refused_and_nothing_imported() {
    let Some(S { t, key, right, dir }) = setup() else { return };
    let o = t.run("bash", &[&key, &format!("file://{}/bundle.asc", t.d()), &right, "mise"]);
    assert!(o.status == 1 && o.has(&format!("is not just {right}")), "{}", o.output);
    let o = t.run("bash", &[&key, &format!("file://{}/other.asc", t.d()), &right, "mise"]);
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(!exists(&t.p("rpm.log")) && !exists(&format!("{dir}/RPM-GPG-KEY-mise")));
}

#[test]
fn a_key_that_can_t_be_fetched_is_exit_2_worth_another_try_a_name_is_only_a_name() {
    let Some(S { t, key, right, .. }) = setup() else { return };
    let o = t.run("bash", &[&key, &format!("file://{}/nothing.asc", t.d()), &right, "mise"]);
    assert_eq!(o.status, 2, "{}", o.output);
    let o = t.run("bash", &[&key, &format!("file://{}/right.asc", t.d()), &right, "../x"]);
    assert_eq!(o.status, 1, "{}", o.output);
}
