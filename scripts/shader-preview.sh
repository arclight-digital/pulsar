#!/usr/bin/env bash
# Render the wallpaper shader for iteration. Edit assets/shaders/pulsar.frag,
# run this, look at the PNG, repeat.
#
#   ./scripts/shader-preview.sh                 1280x720 preview -> .preview/
#   ./scripts/shader-preview.sh 3840 2160       full size
#   ./scripts/shader-preview.sh --ship          write into system_files/ at 4K
#   ./scripts/shader-preview.sh --rebuild       force the render image to rebuild
#
# Rootless podman is fine here -- no GPU, no signing key, nothing privileged.
# The render container is cached after the first run, so iterations are fast.
#
# The program is rust/pulsar-theme's shader-preview
# (src/bin/shader-preview.rs). This runs this checkout's build of it on this
# checkout (PULSAR_CHECKOUT), under this script's name, with the same
# arguments and environment: the build in PULSAR_RUST_BIN when that is set,
# else the one scripts/release-programs makes (exit 2 when it can't). The
# render image (scripts/shader-render.Containerfile) is the Rust toolchain,
# which builds and runs this checkout's render-wallpapers in the container.
bin="${PULSAR_RUST_BIN:-}"
case "${BASH_SOURCE[0]}" in */*) here="${BASH_SOURCE[0]%/*}" ;; *) here=. ;; esac
[ -n "${bin}" ] || bin="$("${here}/release-programs")" || exit 2
PULSAR_CHECKOUT="$(cd "${here}/.." && pwd)" || exit 2
export PULSAR_CHECKOUT
exec -a "$0" "${bin}/shader-preview" "$@"
