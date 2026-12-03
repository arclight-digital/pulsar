#!/usr/bin/env bash
# Derive the image's branding files from assets/.
#
# assets/ is the source of truth. Everything this script writes under
# system_files/ is generated or copied -- re-run it whenever the art changes.
#
# assets/brand/ is the designer's v2 package dropped in whole: svg/, png/ and
# in-os/ keep the package's own layout (and its README.md, which says which
# file goes where) so the next drop is a copy, not a re-sort. Two rules from
# that package decide most of what follows:
#
#   * in-os/ is drawn for the OS. The GDM logo, the Plymouth watermark and the
#     app icon were made at their target sizes by the designer, so they are
#     INSTALLED as supplied, not re-derived here. Re-deriving them from a
#     lockup is what this script used to do, and it is exactly the work the
#     in-os files exist to replace.
#   * The mark is a responsive family: the large drawing above 56px, the
#     heavier `-small` drawing from 20 to 56px. A cut that lands at 56px or
#     below is taken from a small drawing, never shrunk from the large one --
#     shrinking the large one is what the small drawing was drawn to avoid.
#
# The cuts that ARE rendered here (the icon sizes, the About lockups) come
# from the SVG rather than from a finished PNG: each is rasterized well above
# its target and reduced from there, so the small fixed-size cuts get
# supersampled edges instead of second-generation pixels. The reduction runs
# in linear light -- reducing light-on-dark art in sRGB thins the strokes --
# and is followed by a soft unsharp pass to put back the edge a reduction
# costs. The unsharp THRESHOLD is what keeps that pass off the marks' glow
# gradient, which beads and rings if you sharpen it. Raise the amount and you
# get a rim on the wordmark long before the glow survives it.
#
# The icon art is a full 256 tile and is never trimmed; the lockups ARE
# trimmed on purpose, because their cuts are fitted to a fixed panel box.
#
# The program is rust/pulsar-release (src/sync_branding.rs, which says what it does). This
# runs this checkout's build of it under this script's name, with the
# same arguments and environment: the build in PULSAR_RUST_BIN when that
# is set, else the one scripts/release-programs makes (exit 2 when it can't).
#
# Run by hand, in a toolbox with ImageMagick 7 (built with librsvg) and
# fc-scan; scripts/release-programs needs podman, or PULSAR_RUST_BIN.
bin="${PULSAR_RUST_BIN:-}"
case "${BASH_SOURCE[0]}" in */*) here="${BASH_SOURCE[0]%/*}" ;; *) here=. ;; esac
[ -n "${bin}" ] || bin="$("${here}/release-programs")" || exit 2
exec -a "$0" "${bin}/pulsar-release" "$@"
