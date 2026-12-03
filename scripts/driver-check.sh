#!/usr/bin/env bash
# Will tonight's nvidia image build? Asked in the morning, on the base image
# the night will build on.
#
# The program is rust/pulsar-iso (src/driver_check.rs, which says what it does). This
# runs this checkout's build of it under this script's name, with the
# same arguments and environment: the build in PULSAR_RUST_BIN when that
# is set, else the one scripts/release-programs makes (exit 2 when it can't).
bin="${PULSAR_RUST_BIN:-}"
case "${BASH_SOURCE[0]}" in */*) here="${BASH_SOURCE[0]%/*}" ;; *) here=. ;; esac
[ -n "${bin}" ] || bin="$("${here}/release-programs")" || exit 2
exec -a "$0" "${bin}/driver-check" "$@"
