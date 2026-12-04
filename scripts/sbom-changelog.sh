#!/usr/bin/env bash
# Diff two SPDX SBOMs into changelog.json.
#
#   sbom-changelog.sh OLD.spdx.json NEW.spdx.json > changelog.json
#
# This is the thing the nightly image is actually FOR: an image nobody can
# inspect is just a blob you are asked to trust. Every package that appeared,
# vanished, or moved between two builds, with both versions, derived from the
# SBOMs that ship attached to the images themselves -- not from a hand-written
# release note that can quietly disagree with what was built.
#
# Direction (upgraded vs downgraded) is decided by rpmdev-vercmp when it is
# available, because RPM version ordering is not string ordering and not
# `sort -V` either: epochs, tildes (pre-release, sorts BEFORE the base) and
# carets all have rules those get wrong. When rpmdev-vercmp is absent the
# entry is still reported, honestly labelled "changed" rather than guessed at.
# Run this inside a Fedora container to get the real comparator.
#
# Optional metadata, all via env so CI can stamp provenance onto the diff:
#   FROM_REF / TO_REF        image references being compared
#   FROM_DIGEST / TO_DIGEST  their digests
#   GENERATED                ISO-8601 timestamp (defaults to now, UTC)
#
# The program is rust/pulsar-release (src/sbom_changelog.rs, which says what it does). This
# runs this checkout's build of it under this script's name, with the
# same arguments and environment: the build in PULSAR_RUST_BIN when that
# is set, else the one scripts/release-programs makes (exit 2 when it can't).
#
# publish.sh doesn't run this file: it copies the program itself into its
# stage as sbom-changelog.sh and runs it in a Fedora container, which has
# rpmdev-vercmp and no checkout.
bin="${PULSAR_RUST_BIN:-}"
case "${BASH_SOURCE[0]}" in */*) here="${BASH_SOURCE[0]%/*}" ;; *) here=. ;; esac
[ -n "${bin}" ] || bin="$("${here}/release-programs")" || exit 2
exec -a "$0" "${bin}/pulsar-release" "$@"
