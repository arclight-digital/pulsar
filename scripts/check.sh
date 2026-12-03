#!/usr/bin/env bash
# Every cheap check in one place, run before anything expensive: shellcheck,
# the Python compiled, the Containerfiles' RUN bodies, XML, the bats suite
# (again as nobody when run as root), the tests that need tools this host
# may lack in Fedora containers, and the CLI on a host that isn't Pulsar.
# The build host runs it at the top of every nightly and weekly ISO build.
#
# Requires: shellcheck, bats, jq, xmllint (libxml2), python3, podman.
#
# rust/pulsar-gate's check (src/check.rs), which says the rest; scripts/pulsar-gate
# builds and runs it.
here=${BASH_SOURCE[0]%/*}
[ "${here}" != "${BASH_SOURCE[0]}" ] || here=.
exec "${here}/pulsar-gate" check "$@"
