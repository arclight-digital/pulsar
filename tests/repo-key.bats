#!/usr/bin/env bats
# scripts/repo-key.sh, rust/pulsar-release's repo-key, which the image build
# runs for each third-party repository's signing key (the mise, NVIDIA
# container toolkit and kernel-cachyos-addons COPR repos): the key must be
# the pinned one ALONE.

setup() {
    # the entry runs this checkout's build of the release programs
    [ -x "${PULSAR_RUST_BIN:-}/pulsar-release" ] \
        || skip "needs the release programs: PULSAR_RUST_BIN=\$(scripts/release-programs)"
    command -v gpg >/dev/null || skip "needs gpg"
    command -v curl >/dev/null || skip "needs curl"
    KEY="${BATS_TEST_DIRNAME}/../scripts/repo-key.sh"
    T="$BATS_TEST_TMPDIR"
    export GNUPGHOME="${T}/gnupg"; mkdir -m 700 "$GNUPGHOME"
    export REPO_KEY_DIR="${T}/rpm-gpg" REPO_KEY_RETRY_S=0
    # rpm stands in: what it was asked to import
    mkdir -p "${T}/bin"
    printf '#!/bin/sh\necho "$*" >> "%s/rpm.log"\n' "$T" > "${T}/bin/rpm"
    chmod +x "${T}/bin/rpm"
    export PATH="${T}/bin:${PATH}"
    for who in right other; do
        gpg --batch --pinentry-mode loopback --passphrase '' --quick-gen-key "${who} <${who}@example.test>" ed25519 sign never 2>/dev/null
        gpg --batch --armor --export "${who}@example.test" > "${T}/${who}.asc"
    done
    RIGHT=$(gpg --batch --with-colons --fingerprint right@example.test | awk -F: '$1 == "fpr" { print $10; exit }')
    cat "${T}/right.asc" "${T}/other.asc" > "${T}/bundle.asc"
}

@test "the pinned key alone is installed and imported, and its path printed" {
    run bash "$KEY" "file://${T}/right.asc" "$RIGHT" mise
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    [ "$output" = "${REPO_KEY_DIR}/RPM-GPG-KEY-mise" ]
    cmp -s "${T}/right.asc" "${REPO_KEY_DIR}/RPM-GPG-KEY-mise"
    grep -qx -- "--import ${REPO_KEY_DIR}/RPM-GPG-KEY-mise" "${T}/rpm.log"
}

@test "a bundle with another key beside the pinned one, or another key, is refused and nothing imported" {
    run bash "$KEY" "file://${T}/bundle.asc" "$RIGHT" mise
    [ "$status" -eq 1 ] && [[ "$output" == *"is not just ${RIGHT}"* ]] || { echo "$output"; false; }
    run bash "$KEY" "file://${T}/other.asc" "$RIGHT" mise
    [ "$status" -eq 1 ] || { echo "$output"; false; }
    [ ! -e "${T}/rpm.log" ] && [ ! -e "${REPO_KEY_DIR}/RPM-GPG-KEY-mise" ]
}

@test "a key that can't be fetched is exit 2 (worth another try); a name is only a name" {
    run bash "$KEY" "file://${T}/nothing.asc" "$RIGHT" mise
    [ "$status" -eq 2 ] || { echo "$output"; false; }
    run bash "$KEY" "file://${T}/right.asc" "$RIGHT" "../x"
    [ "$status" -eq 1 ] || { echo "$output"; false; }
}
