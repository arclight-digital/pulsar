#!/usr/bin/env bats
# scripts/pulsar-signer.py, the reference signer (production is halo's signd):
# it holds the Secure Boot key, so it listens on one private interface only.

setup() {
    S="${PULSAR_SIGNER:-${BATS_TEST_DIRNAME}/../scripts/pulsar-signer.py}"
    T="$BATS_TEST_TMPDIR"
    : > "${T}/key.pem"; : > "${T}/cert.der"; printf '#!/bin/sh\n' > "${T}/sign-file"
    export PULSAR_SIGNER_KEY="${T}/key.pem" PULSAR_SIGNER_CERT="${T}/cert.der" PULSAR_SIGNER_SIGN_FILE="${T}/sign-file"
    head -c 48 /dev/urandom | base64 -w0 > "${T}/token"; export PULSAR_SIGNER_TOKEN_FILE="${T}/token"
}

@test "every interface is refused, however it's spelled: empty, 0.0.0.0, ::" {
    for b in "" 0.0.0.0 "::"; do
        PULSAR_SIGNER_BIND="$b" run timeout 5 "$S"
        [ "$status" -ne 0 ] && [ "$status" -ne 124 ] && [[ "$output" == *"refusing to bind every interface"* ]] \
            || { echo "bind '$b': $status $output"; false; }
    done
}
