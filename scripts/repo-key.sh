#!/usr/bin/env bash
# repo-key.sh <url> <fingerprint> <name>: a third-party repository's signing
# key for the image build, fetched and pinned.
#
# The key at <url> must be exactly one primary key, and that key's
# fingerprint must be <fingerprint>: a bundle with another key beside the
# right one passes an "is the right key in the rpmdb" check, and rpm imports
# every key in it. Then it goes in as /etc/pki/rpm-gpg/RPM-GPG-KEY-<name>,
# is imported, and the path is printed, for the repo file's
# gpgkey=file://... . A gpgkey= URL instead would let dnf fetch and trust
# whatever key the server hands over later, with no check at all (libdnf5
# imports a repo's keys on a signature it can't verify, and -y says yes).
#
# Exits 2 when the key can't be fetched (worth another try), 1 when it is
# the wrong key (not worth one: that is the server's answer).
#
# The program is rust/pulsar-release (src/repo_key.rs, which says what it does). This
# runs this checkout's build of it under this script's name, with the
# same arguments and environment: the build in PULSAR_RUST_BIN when that
# is set, else the one scripts/release-programs makes (exit 2 when it can't).
#
# The image build doesn't run this file: the rust stage of Containerfile
# and of Containerfile.nvidia builds pulsar-release, and the steps that pin
# a key mount it at /run/repo-key.sh and run it there, under this name.
bin="${PULSAR_RUST_BIN:-}"
case "${BASH_SOURCE[0]}" in */*) here="${BASH_SOURCE[0]%/*}" ;; *) here=. ;; esac
[ -n "${bin}" ] || bin="$("${here}/release-programs")" || exit 2
exec -a "$0" "${bin}/pulsar-release" "$@"
