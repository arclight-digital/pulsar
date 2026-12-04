#!/usr/bin/env bash
# Exercise the whole rechunk path against a toy image, in minutes, anywhere.
#
# The rechunk half of the build is where everything has actually broken --
# --from resolving to a registry pull instead of local storage, /mnt vs
# /var/mnt, podman version skew on containers-storage:, layer counts -- and
# until this script it was also the half with no local path. Every question
# cost a 30-minute CI round trip, or, on a day GitHub Actions is degraded,
# could not be asked at all.
#
# A toy image answers the same questions as the real one. It is silverblue
# plus three marker files, so it chunks in minutes rather than half an hour,
# and every mechanism under test -- reference resolution, the mount, the
# metadata round trip -- behaves identically regardless of how much content
# sits behind it.
#
# The toy is deliberately named like production. `localhost/foo` is not a
# registry, so a reference that falls back to a registry pull fails loudly;
# `ghcr.io/...` IS one, so the same fallback silently pulls a DIFFERENT image
# and the build ships content it never built. That is the bug this repo hit,
# and the reason it survived weeks of local builds: scripts/build.sh used a
# name shape that could not reproduce it. A self-test that tests the safe
# name shape tests nothing.
#
# Usage:
#   rechunk-selftest.sh                  build the toy, then ask everything
#   rechunk-selftest.sh --no-build       reuse a toy image already built
#   rechunk-selftest.sh --work DIR       where layouts go (needs a few GB)
#   rechunk-selftest.sh --quick          reference resolution only, no chunk
#
# Exit: 0 all questions answered and the answers are good, 1 a check failed,
#       2 could not determine.
#
# The program is rust/pulsar-release (src/rechunk_selftest.rs, which says what it does). This
# runs this checkout's build of it under this script's name, with the
# same arguments and environment: the build in PULSAR_RUST_BIN when that
# is set, else the one scripts/release-programs makes (exit 2 when it can't).
bin="${PULSAR_RUST_BIN:-}"
case "${BASH_SOURCE[0]}" in */*) here="${BASH_SOURCE[0]%/*}" ;; *) here=. ;; esac
[ -n "${bin}" ] || bin="$("${here}/release-programs")" || exit 2
exec -a "$0" "${bin}/pulsar-release" "$@"
