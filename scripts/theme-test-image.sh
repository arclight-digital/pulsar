#!/usr/bin/env bash
# Build a local test image: the published pulsar-nvidia image with THIS
# branch's theming overlaid, so it can be rebased onto and lived in before
# the change merges. Not part of the nightly; a one-off for trying the theme
# engine on real hardware.
#
#   scripts/theme-test-image.sh [--no-save]
#
# Produces localhost/pulsar-theming-test:latest and, unless --no-save,
# /var/tmp/pulsar-theming-test.ociarchive for root to rebase from:
#
#   sudo rpm-ostree rebase ostree-unverified-image:oci-archive:/var/tmp/pulsar-theming-test.ociarchive
#
# and back to the real tag afterwards (rpm-ostree, not bootc, because bootc
# switch would drop layered packages):
#
#   sudo rpm-ostree rebase ostree-unverified-registry:ghcr.io/arclight-digital/pulsar-nvidia:latest
#
# The theme engine and its apps (Themes, Settings, the welcome and its
# What's New) are this branch's Rust programs, built in the toolchain the
# Containerfile's rust stage pins and put where the image has them. The
# image's own theme step (wallpapers to JPEG XL, its checks) is not run here:
# renders from scripts/render-theme-wallpapers.py go in as PNG; without them
# the image still builds, and themes use the brand wallpapers.
#
# rust/pulsar-gate's theme-test-image (src/theme_test_image.rs), which says the rest; scripts/pulsar-gate
# builds and runs it.
here=${BASH_SOURCE[0]%/*}
[ "${here}" != "${BASH_SOURCE[0]}" ] || here=.
exec "${here}/pulsar-gate" theme-test-image "$@"
