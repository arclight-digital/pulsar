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
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BASE=${THEME_TEST_BASE:-ghcr.io/arclight-digital/pulsar-nvidia:latest}
TAG=localhost/pulsar-theming-test:latest
ARCHIVE=/var/tmp/pulsar-theming-test.ociarchive
SAVE=yes
[ "${1:-}" = --no-save ] && SAVE=no

say() { printf '\n==> %s\n' "$*"; }

# The CLI is the Rust front at /usr/bin/pulsar (rust/pulsar-cli), which hands
# what it hasn't ported to the bash at /usr/libexec/pulsar/pulsar-sh. The
# front and the theme programs are built with the toolchain the
# Containerfile's rust stage pins.
apps="pulsar-theme pulsar-theme-picker pulsar-settings pulsar-welcome pulsar_whats_new"
toolchain=$(awk '$1 == "FROM" && $3 == "AS" && $4 == "rust" { print $2; exit }' "${REPO}/Containerfile")
[ -n "${toolchain}" ] || { echo "FATAL: could not find the rust stage's toolchain in Containerfile" >&2; exit 1; }

n=$(find "${REPO}/system_files/usr/share/pulsar/themes" -path '*/backgrounds/*.png' | wc -l)
echo "theme wallpaper renders present: ${n} (0 means themes fall back to the brand wallpapers)"

cf=$(mktemp)
trap 'rm -f "${cf}"' EXIT
cat > "${cf}" <<EOF
FROM ${toolchain} AS front
COPY rust/ /src/rust/
RUN cd /src/rust && CARGO_HOME=/tmp/cargo cargo build --offline --locked --release \\
      -p pulsar-cli -p pulsar-theme -p pulsar-theme-picker -p pulsar-settings -p pulsar-welcome && \\
    mkdir -p /out && for p in ${apps}; do install -m 0755 "target/release/\${p}" /out/ || exit 1; done

FROM ${BASE}
# The branch's overlay: themes, templates, extension, units, presets, the
# zz0/zz1 overrides and the picker's .desktop, plus the CLI verb.
COPY system_files/ /
COPY --from=front /src/rust/target/release/pulsar /usr/bin/pulsar
COPY cli/pulsar /usr/libexec/pulsar/pulsar-sh
COPY cli/lib/ /usr/lib/pulsar/cli/
COPY --from=front /out/ /usr/libexec/pulsar/
RUN glib-compile-schemas /usr/share/glib-2.0/schemas && \\
    systemctl --global enable pulsar-theme-init.service && \\
    systemctl --global enable pulsar-theme-notice.service && \\
    for u in pulsar-theme-init.service pulsar-theme-notice.service; do \\
      grep -qx "enable \${u}" /usr/lib/systemd/user-preset/50-pulsar.preset || \\
        { echo "FATAL: \${u} is enabled --global here but missing from the user preset"; exit 1; }; \\
    done && \\
    pulsar theme list && \\
    dnf5 clean all && \\
    rm -rf /tmp/* /var/cache/libdnf5 /var/cache/ldconfig /var/log/dnf5.log && \\
    bootc container lint
EOF

say "building ${TAG} from ${BASE}"
podman build --pull=newer -t "${TAG}" -f "${cf}" "${REPO}"

if [ "${SAVE}" = yes ]; then
  say "saving ${ARCHIVE}"
  rm -f "${ARCHIVE}"
  podman save --format oci-archive -o "${ARCHIVE}" "${TAG}"
  ls -lh "${ARCHIVE}"
fi
say "done"
