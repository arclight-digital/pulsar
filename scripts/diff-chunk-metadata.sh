#!/usr/bin/env bash
# Did the rechunk change any file's mode or ownership on the way through?
#
# rpm-ostree compose build-chunked-oci re-slices a finished image by writing
# it through an ostree commit and exporting fresh layers. That round trip is
# supposed to be metadata-preserving, and mostly is -- but there is a known
# upstream class of bug where directory permissions and ownership come out
# different from the base commit. On an image that carries an enrolled Secure
# Boot key and signed kmods, "mostly" is not the standard: a mode that drifts
# on /usr/lib/modules or an ownership change under /etc/pki is the kind of
# thing that is invisible until a machine refuses to boot or a signature stops
# verifying, and by then it has shipped.
#
# So the build asks, instead of trusting the tool. Both sides are listed with
# tar, so the comparison is apples to apples: symbolic modes and numeric
# uid/gid from the same producer, never `find` on one side and tar on the
# other. Neither side is unpacked -- the source streams through `podman
# export` and the chunked side is read straight out of the layout's blobs.
#
# Two transformations are EXPECTED and are not drift:
#
#   /etc -> /usr/etc   ostree stores the commit's /etc under /usr/etc, so
#                      chunked usr/etc/foo is compared against source etc/foo.
#   /var emptied       bootc owns /var at runtime; the image is not where its
#                      content lives. Only usr/ and etc/ are compared.
#
# Usage:
#   diff-chunk-metadata.sh <source-image> <oci-layout-dir> <tag>
#
# Exit: 0 clean (or benign drift, reported), 1 drift that must not ship,
#       2 could not determine.
#
# "Could not determine" is not clean, for the reason check-scx-btf gives:
# a gate that degrades to a guess is how the thing it guards gets shipped.
#
# The program is rust/pulsar-release (src/diff_chunk_metadata.rs, which says what it does). This
# runs this checkout's build of it under this script's name, with the
# same arguments and environment: the build in PULSAR_RUST_BIN when that
# is set, else the one scripts/release-programs makes (exit 2 when it can't).
bin="${PULSAR_RUST_BIN:-}"
case "${BASH_SOURCE[0]}" in */*) here="${BASH_SOURCE[0]%/*}" ;; *) here=. ;; esac
[ -n "${bin}" ] || bin="$("${here}/release-programs")" || exit 2
exec -a "$0" "${bin}/pulsar-release" "$@"
