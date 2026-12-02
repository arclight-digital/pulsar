#!/usr/bin/env bash
# Build Pulsar. The same way, everywhere.
#
# This used to be a convenience wrapper for local testing while CI carried the
# real pipeline inline, and the two drifted in ways that mattered: CI stamped a
# version and rendered wallpapers, this did not; CI rechunked and verified,
# this had no path to either. The rechunk half was where every recent bug
# lived, and it was the half with no local path -- so each question cost a
# 30-minute CI round trip, and during a GitHub Actions incident could not be
# asked at all.
#
# So the pipeline lives here now and CI calls it. A build on a workstation, on
# a build host, and on a runner run the same code; what differs is only which
# flags get passed and which credentials exist.
#
#   ./scripts/build.sh                          both variants, no rechunk
#   ./scripts/build.sh --verify vanilla         rechunk + assert, no push
#   ./scripts/build.sh --version 44.20260806.3 --verify --push
#
# Options:
#   --variant V         vanilla | nvidia | all            (default: all)
#   --version TAG       stamp os-release and the version label. Required to
#                       push: an unstamped image cannot be verified, because
#                       the assertion works by reading the stamp back out.
#   --rechunk           re-slice into package-grouped layers
#   --verify            assert content and metadata after the rechunk; implies
#                       --rechunk, because there is nothing to assert without
#                       one
#   --push              push to the registry (implies --verify: nothing ships
#                       without having been checked)
#   --image NAME        vanilla image name    (default: localhost/pulsar)
#   --image-nvidia NAME nvidia image name     (default: localhost/pulsar-nvidia)
#   --signer-url URL    signing oracle, required for nvidia
#   --signer-token-file PATH
#   --signer-ca-file PATH
#                       the signer's TLS certificate. Required when the URL is
#                       https: it is self-signed on a VPC address, and the
#                       build container's CA bundle has never heard of it.
#   --work DIR          where OCI layouts go; needs several GB. Both this and
#                       the podman store are checked for free space before the
#                       build starts; PULSAR_MIN_FREE_GB moves the floor (GB,
#                       default 10) and 0 turns the check off.
#   --no-wallpapers     skip the shader renders, brand and theme (they are
#                       gitignored PNGs, so skipping means the image ships
#                       without them; themes then use the brand pair)
#   --no-floating-tags  push the version tag ONLY: :latest and :<fedora> in the
#                       REGISTRY stay where they are. What a manual build wants
#                       -- a debugging image that moves :latest is what every
#                       user pulls on their next bootc upgrade. Note this
#                       governs the registry alone; the local podman tags below
#                       still move, because the rechunk, the SBOM scan and the
#                       manifest extraction all read :<fedora> out of local
#                       storage. On a workstation that repoints the local
#                       :latest this script's own closing hint names.
#   --promote-only      build nothing: move :<fedora> and :latest onto what an
#                       earlier --push --no-floating-tags run of this same
#                       --version left in --work. For the boot gate: the
#                       build pushes version tags and stops, a VM boots them,
#                       and this runs once they pass. Refuses unless each
#                       layout still holds --version and its manifest is the
#                       digest that run pushed -- the one that was gated.
#   --allow-existing-version
#                       publish a version tag the guard would not clear. The
#                       push refuses by default, because that tag is the one
#                       thing here that promises not to move. Two cases want
#                       this flag, both human-initiated and neither of them
#                       the nightly: a deliberate replacement, and the FIRST
#                       push of a brand-new image name, which ghcr.io reports
#                       as 403 rather than 404 -- indistinguishable from a
#                       credential that has gone stale.
#
# The nvidia variant no longer needs root or a local key: the signing key
# lives on the signer host and this only needs a token. See
# scripts/sign-file-oracle.
#
# Exit 0 every variant asked for shipped. Exit 4, with --variant all only:
# vanilla shipped and nvidia is HELD BACK -- its build, rechunk, checks or
# push failed, the reason is in ${WORK}/nvidia-held, and there is no
# ${WORK}/digest-nvidia. Exit 2 is a usage or configuration error, anything
# else a failure that shipped nothing worth having.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
FEDORA_VERSION="${FEDORA_VERSION:-45}"

# The image the vanilla Containerfile derives from. Named here as well as
# there because build_vanilla records which digest of it this build used, and
# two spellings of the same registry path would be two things to keep in step.
BASE_IMAGE="${BASE_IMAGE:-quay.io/fedora-ostree-desktops/silverblue}"
BASE_DIGEST=""
BASE_INPUTHASH=""
REVISION="$(git -C "${REPO}" rev-parse HEAD 2>/dev/null || echo unknown)"
git -C "${REPO}" diff --quiet HEAD 2>/dev/null || REVISION="${REVISION}-dirty"

VARIANT=all
VERSION=""
DO_RECHUNK=no
DO_VERIFY=no
DO_PUSH=no
DO_WALLPAPERS=yes
NO_FLOATING_TAGS=no
ALLOW_EXISTING_VERSION=no
PROMOTE_ONLY=no
IMAGE="${IMAGE:-localhost/pulsar}"
IMAGE_NVIDIA="${IMAGE_NVIDIA:-localhost/pulsar-nvidia}"
SIGNER_URL="${PULSAR_SIGNER_URL:-}"
SIGNER_TOKEN_FILE="${PULSAR_SIGNER_TOKEN_FILE:-}"
SIGNER_CA_FILE="${PULSAR_SIGNER_CA_FILE:-}"
WORK="${PULSAR_BUILD_WORK:-${XDG_CACHE_HOME:-${HOME}/.cache}/pulsar-build}"

while [ $# -gt 0 ]; do
  case "$1" in
    --variant)           VARIANT="${2:?}"; shift ;;
    --version)           VERSION="${2:?}"; shift ;;
    --rechunk)           DO_RECHUNK=yes ;;
    --verify)            DO_VERIFY=yes; DO_RECHUNK=yes ;;
    --push)              DO_PUSH=yes; DO_VERIFY=yes; DO_RECHUNK=yes ;;
    --image)             IMAGE="${2:?}"; shift ;;
    --image-nvidia)      IMAGE_NVIDIA="${2:?}"; shift ;;
    --signer-url)        SIGNER_URL="${2:?}"; shift ;;
    --signer-token-file) SIGNER_TOKEN_FILE="${2:?}"; shift ;;
    --signer-ca-file)    SIGNER_CA_FILE="${2:?}"; shift ;;
    --work)              WORK="${2:?}"; shift ;;
    --no-wallpapers)     DO_WALLPAPERS=no ;;
    --no-floating-tags)  NO_FLOATING_TAGS=yes ;;
    --promote-only)      PROMOTE_ONLY=yes ;;
    --allow-existing-version) ALLOW_EXISTING_VERSION=yes ;;
    vanilla|nvidia|all)  VARIANT="$1" ;;
    # From the header itself, not a line range: the range was '2,50p' and the
    # header has grown since, which is how a --help quietly starts truncating.
    -h|--help)           awk 'NR>1 && /^#/{sub(/^# ?/,""); print; next} NR>1{exit}' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

case "${VARIANT}" in vanilla|nvidia|all) ;; *) echo "bad --variant" >&2; exit 2 ;; esac
if [ "${PROMOTE_ONLY}" = yes ] && [ -z "${VERSION}" ]; then
  echo "--promote-only requires --version: it promotes one build, and checks it is that one" >&2
  exit 2
fi
# The base half of the Containerfile (Fedora, the third-party packages, the
# kernel bits), its own image: what the gate assembles a commit on. After the
# options, so it follows --image.
IMAGE_BASE="${IMAGE_BASE:-${IMAGE}-base}"
# what the vanilla image is recorded as built on (build_vanilla sets it)
BASE_IMAGE_REF=""
# The images' own description, set on the build and again on the rechunk:
# labels carry through FROM, so without it they'd say pulsar-base's.
PULSAR_DESCRIPTION="Pulsar: stylish, atomic, modern Linux, rebuilt every night. https://getpulsar.dev"

if [ "${DO_PUSH}" = yes ] && [ -z "${VERSION}" ]; then
  echo "--push requires --version: the content assertion reads the stamp back" >&2
  exit 2
fi

# A -dev version never moves the floating tags. Until 2026-10-01 next-version.sh
# gave every manual build a -dev version, and this was the belt beside the
# --no-floating-tags that nightly.sh passes for the manual channel. Manual
# builds now take the next number in the series like any build, so they can be
# promoted by moving :latest alone; what keeps one off :latest until then is
# that flag, not this check. The check still stops a -dev version given by hand
# (a debugging build) from reaching every user's next bootc upgrade.
# Checked here rather than in push() so it costs nothing and fails before the
# tool probe below -- an hour of building is a bad place to learn this.
if [ "${DO_PUSH}" = yes ] && [ "${NO_FLOATING_TAGS}" = no ]; then
  case "${VERSION}" in
    *-dev)
      echo "refusing to move :latest and :${FEDORA_VERSION} onto ${VERSION}" >&2
      echo "a -dev version is a debugging build: pass --no-floating-tags" >&2
      exit 2 ;;
  esac
fi

for tool in podman skopeo jq tar; do
  command -v "${tool}" >/dev/null || { echo "missing: ${tool}" >&2; exit 2; }
done
mkdir -p "${WORK}"

# ---------------------------------------------------------------------------
# The store, as podman has it rather than as a constant. CI puts it on a big
# temp disk, a workstation leaves it under $HOME. The tool has to see the same
# store the build wrote to, which means the same absolute path AFTER symlink
# resolution -- the library resolves the configured graphroot and refuses a
# store whose database recorded something else. Inside an ostree image /mnt is
# a symlink to var/mnt, so a /mnt graphroot has to be mounted at /var/mnt to
# land back on what storage.conf declares.
# ---------------------------------------------------------------------------
GRAPHROOT="$(podman info --format '{{.Store.GraphRoot}}')"
RUNROOT="$(podman info --format '{{.Store.RunRoot}}')"
DRIVER="$(podman info --format '{{.Store.GraphDriverName}}')"
[ -n "${GRAPHROOT}" ] || { echo "cannot read the podman store" >&2; exit 2; }

resolve_mount() { case "$1" in /mnt/*) printf '/var%s' "$1" ;; *) printf '%s' "$1" ;; esac; }
GRAPHROOT_TARGET="$(resolve_mount "${GRAPHROOT}")"
WORK_TARGET="$(resolve_mount "${WORK}")"

STORAGE_CONF="${WORK}/storage.conf"
printf '[storage]\ndriver = "%s"\ngraphroot = "%s"\nrunroot = "%s"\n' \
  "${DRIVER}" "${GRAPHROOT}" "${RUNROOT}" > "${STORAGE_CONF}"

say() { printf '\n==> %s\n' "$*"; }

# ---------------------------------------------------------------------------
# Does the store have anywhere to put an image?
#
# Asked here because of how it reads when nobody asks. On 2026-09-01 the build
# cache volume was at zero free before the build started -- the builder's own
# log said `(0 free)` at mount -- and the night died three minutes later at
# STEP 3 with "rpmfusion release RPMs unreachable after 3 attempts". Nothing
# was wrong with rpmfusion. rpm had said so plainly two lines above, "needs
# 60KB more space on the / filesystem", inside a retry loop written for slow
# mirrors and unable to tell one from a full disk. An hour of a maintainer's
# morning went to the wrong question.
#
# The floor is deliberately a floor and not an estimate of what a build needs.
# Guessing the working set wrong in the other direction refuses builds that
# would have finished, which is a worse failure than the one being fixed. What
# runs out mid-build instead is caught by the Containerfile's retry loops,
# which now name the disk rather than the mirror.
#
# TEN IS KNOWN TO BE TOO LOW, and is held here anyway on purpose, so that the
# next person to read this does not "fix" it blind. The two images are about
# 17 GB before intermediates, the OCI layouts and the base, so a volume that
# was going to run out cannot be caught by a floor of ten -- it catches only a
# disk with nothing at all left, which is what 2026-08-31 was and is not the
# general case.
#
# It stays until there is a number to move it to. Nothing has ever measured
# what a build of this actually uses: the builder's reclaim targets 60 GB
# before it starts, this refuses under 10, and both figures were reasoned to
# rather than read off anything. Raising it to a guess in between would refuse
# nights that would have finished -- the failure this file already argues is
# worse than the one being fixed -- and would refuse them before the low-water
# line below could report the figure that settles the argument. First
# completed build, then the number.
#
# When it moves it should move in one place. run-build.sh on the builder
# prints its own message about the cache being full; that message and this
# refusal describe the same filesystem, and reading them both out of
# PULSAR_MIN_FREE_GB in /etc/pulsar/build.env is how they stay from drifting
# into claiming different things about it.
#
# Both filesystems, because they are two on a workstation -- the store under
# $HOME and ${WORK} wherever --work pointed -- and one on a builder, where the
# cache volume carries both.
# ---------------------------------------------------------------------------
MIN_FREE_GB="${PULSAR_MIN_FREE_GB:-10}"
# A floor that is not a number would fail the comparison below rather than the
# build, and `[: integer expression expected` is not a thing anyone should have
# to debug on a build host at three in the morning.
case "${MIN_FREE_GB}" in
  *[!0-9]*|"") echo "PULSAR_MIN_FREE_GB is not a whole number of GB: ${MIN_FREE_GB}" >&2; exit 2 ;;
esac

free_gb()  { df -Pk "$1" 2>/dev/null | awk 'NR==2 { print int($4 / 1048576) }'; }
mount_of() { df -Pk "$1" 2>/dev/null | awk 'NR==2 { print $NF }'; }

check_space() {
  [ "${MIN_FREE_GB}" -gt 0 ] || { echo "PULSAR_MIN_FREE_GB=0: not checking free space" >&2; return 0; }

  say "free space"
  local path free short=no
  for path in "${GRAPHROOT}" "${WORK}"; do
    # The second path when both are on one filesystem: reporting the same
    # number twice under two names reads like two answers agreeing.
    [ "${path}" = "${WORK}" ] && [ "$(mount_of "${WORK}")" = "$(mount_of "${GRAPHROOT}")" ] && continue

    free="$(free_gb "${path}")"
    if [ -z "${free}" ]; then
      # A df that cannot answer is not a full disk, and must not be reported
      # as one. Say so and carry on: the build's own failure will be honest.
      echo "  ${path}: cannot read free space; not checking it" >&2
      continue
    fi
    echo "  ${path}: ${free} GB free ($(mount_of "${path}"))"
    [ "${free}" -lt "${MIN_FREE_GB}" ] && short=yes
  done

  [ "${short}" = no ] && return 0

  echo "refusing to start a build with less than ${MIN_FREE_GB} GB free." >&2
  echo "This build cannot finish, and a build that runs out of disk reports it" >&2
  echo "as whichever mirror it was talking to at the time." >&2
  echo "Reclaim the store -- podman image prune --all -- or pass a different" >&2
  echo "floor in PULSAR_MIN_FREE_GB (0 disables the check entirely)." >&2
  exit 2
}

# ---------------------------------------------------------------------------
# What the build actually used, so the floor above can stop being a number
# somebody picked.
#
# Until this existed there was nothing in any log to pick one FROM. The build
# reported what it started with and never mentioned disk again, so every
# argument about the floor was an argument about estimates -- 10 GB because it
# was safe, 30 GB because 10 was useless, 60 GB because that is what the
# reclaim targets. The figure that settles it is the LEAST free space the
# build ever had, and that moment is somewhere in the middle of a rechunk and
# gone by the time anything prints.
#
# Sampled at the phase boundaries rather than continuously: df costs nothing,
# but sampling inside `podman build` would mean wrapping podman build. The
# boundaries bracket every expensive step, so the true trough is at worst one
# phase deeper than what this reports and a floor read off it errs high, which
# is the direction a floor should err.
#
# Measured even when the check is disabled. PULSAR_MIN_FREE_GB=0 turns off the
# refusal; it is not a request to stop looking.
# ---------------------------------------------------------------------------
SPACE_LOW=""
SPACE_LOW_AT=""

note_space() {
  local path free
  for path in "${GRAPHROOT}" "${WORK}"; do
    free="$(free_gb "${path}")"
    [ -n "${free}" ] || continue
    if [ -z "${SPACE_LOW}" ] || [ "${free}" -lt "${SPACE_LOW}" ]; then
      SPACE_LOW="${free}"
      SPACE_LOW_AT="$1"
    fi
  done
}

report_space() {
  [ -n "${SPACE_LOW}" ] || return 0
  echo
  echo "disk low-water: ${SPACE_LOW} GB free, after ${SPACE_LOW_AT}"
  [ "${MIN_FREE_GB}" -gt 0 ] && echo "  floor is ${MIN_FREE_GB} GB (PULSAR_MIN_FREE_GB)"
  return 0
}

# ---------------------------------------------------------------------------
# Wallpapers are rendered from assets/shaders/pulsar.frag rather than
# committed -- they are 4K PNGs, fully reproducible from the shader, and
# gitignored. This has to happen BEFORE the build, because the Containerfile
# only COPYs system_files/ and the build container has no GL stack.
# ---------------------------------------------------------------------------
render_wallpapers() {
  [ "${DO_WALLPAPERS}" = yes ] || { echo "skipping wallpapers (--no-wallpapers)"; return 0; }
  if ! python3 -c 'import moderngl, numpy, PIL' 2>/dev/null; then
    echo "wallpaper render needs moderngl, numpy and pillow." >&2
    echo "install them, or pass --no-wallpapers to ship without them." >&2
    exit 2
  fi
  say "rendering wallpapers"
  python3 "${REPO}/scripts/render-wallpapers.py"
  # Each theme's own wallpapers, from the same shader family, as PNG into the
  # theme dirs; the Containerfile converts them to JPEG XL. Same toolchain,
  # same gitignore treatment, and --no-wallpapers skips both (themes then
  # fall back to the brand pair above).
  say "rendering theme wallpapers"
  python3 "${REPO}/scripts/render-theme-wallpapers.py"
}

build_vanilla() {
  say "building ${IMAGE}:${FEDORA_VERSION}"
  # --pull=newer or this rebuilds the same bytes forever: podman's default
  # pull policy is "missing", so a cached silverblue:44 is reused and every
  # RUN then cache-hits. No new kernel, no security updates.
  local -a tags=(-t "${IMAGE}:${FEDORA_VERSION}" -t "${IMAGE}:latest")
  [ -n "${VERSION}" ] && tags+=(-t "${IMAGE}:${VERSION}")

  # The base stage first, on its own. Pushed (a pushed build), it is
  # ${IMAGE_BASE}:<version>, and the image records its digest: the gate
  # builds a commit's half on exactly that
  # (scripts/assemble), as digital.arclight.pulsar.base-image, set again on
  # the rechunk with the other labels. The rest builds FROM the local copy (BASE=), so the
  # base isn't pulled back down; --pull=never there, as the base build just
  # pulled silverblue --pull=newer and nothing else is pulled.
  local base_local="localhost/pulsar-base-build:${VERSION:-local}"
  local -a base_label=()
  say "building the base stage"
  # It is public (so a release's input can be inspected), and not a system:
  # the description, which ghcr shows on the package's page, says so; the
  # source label links the package to the repository on GitHub.
  podman build --pull=newer --target base \
    --file "${REPO}/Containerfile" \
    --build-arg FEDORA_VERSION="${FEDORA_VERSION}" \
    --label "org.opencontainers.image.source=${PULSAR_SOURCE_URL:-https://github.com/arclight-digital/pulsar}" \
    --label "org.opencontainers.image.description=Build input for Pulsar: Fedora Silverblue with the third-party packages Pulsar adds, none of Pulsar's own files. Not an operating system to install; use ghcr.io/arclight-digital/pulsar." \
    -t "${base_local}" \
    "${REPO}"
  if [ "${DO_PUSH}" = yes ] && [ -n "${VERSION}" ]; then
    say "pushing ${IMAGE_BASE}:${VERSION}"
    skopeo copy --digestfile "${WORK}/digest-base" \
      "containers-storage:${base_local}" "docker://${IMAGE_BASE}:${VERSION}"
    BASE_IMAGE_REF="${IMAGE_BASE}@$(cat "${WORK}/digest-base")"
    base_label=(--label "digital.arclight.pulsar.base-image=${BASE_IMAGE_REF}")
    echo "${IMAGE_BASE} digest: $(cat "${WORK}/digest-base")"
  fi
  say "building ${IMAGE}:${FEDORA_VERSION} on the base"
  podman build --pull=never \
    --file "${REPO}/Containerfile" \
    --build-arg FEDORA_VERSION="${FEDORA_VERSION}" \
    --build-arg PULSAR_VERSION="${VERSION}" \
    --build-arg BASE="${base_local}" \
    --label "org.opencontainers.image.description=${PULSAR_DESCRIPTION}" \
    "${base_label[@]}" \
    "${tags[@]}" \
    "${REPO}"

  # What this build was actually built FROM, recorded so the next night can
  # ask whether there is anything to build at all -- see base_moved() in
  # nightly.sh. Read out of LOCAL STORAGE here rather than resolved from the
  # registry beforehand: --pull=newer may move the tag between the two, and
  # the digest worth recording is the one this build used, not the one that
  # was current a minute earlier.
  #
  # THIS IS THE PER-ARCH MANIFEST DIGEST, not the digest of the multi-arch
  # index the tag points at -- podman keeps the manifest of the image it
  # actually pulled, and `skopeo inspect` on the same tag reports the index
  # instead. Whatever reads this label has to resolve the index before it
  # compares; nightly.sh does, and the two nights before it learned to were
  # published for nothing.
  #
  # Best effort. It is metadata for an optimisation, so a podman that cannot
  # answer costs a redundant build later, never a wrong image now.
  BASE_DIGEST="$(podman image inspect "${BASE_IMAGE}:${FEDORA_VERSION}" \
                   --format '{{.Digest}}' 2>/dev/null || true)"
  [ -n "${BASE_DIGEST}" ] \
    || echo "NOTE: could not read the base image digest; tomorrow will rebuild blind" >&2

  # AND WHAT THAT DIGEST DOES NOT SAY: whether anything in it changed. quay
  # rebuilds silverblue:${FEDORA_VERSION} every night and pushes it whether or
  # not a package moved, so the digest above is a new one most mornings while
  # the package set inside is byte for byte the one users already run --
  # 2026-08-18 and 2026-08-19 were two such images, and the second shipped a
  # changelog of zeros.
  #
  # rpm-ostree's input hash is the compose's inputs, the treefile and the
  # resolved NEVRAs. Equal input hashes mean an identical package set however
  # far the digest travelled, which is the question the gate is actually
  # asking. Recorded under our own name rather than read back off the
  # inherited `rpmostree.inputhash`: that one rides along by accident of the
  # chunker and describes whatever composed last, and a gate that SKIPS on a
  # label it does not own is a missed update nobody sees.
  BASE_INPUTHASH="$(podman image inspect "${BASE_IMAGE}:${FEDORA_VERSION}" \
                      --format '{{index .Labels "rpmostree.inputhash"}}' 2>/dev/null || true)"
  # What a Go template prints for a key that is not there. The gate reads an
  # empty string as "nothing recorded" and builds; it must not read the words
  # `<no value>` as a hash that simply never matches, which is the same night
  # spelled less legibly.
  [ "${BASE_INPUTHASH}" = "<no value>" ] && BASE_INPUTHASH=""
  if [ -z "${BASE_INPUTHASH}" ]; then
    echo "NOTE: the base carries no rpmostree.inputhash, so tomorrow's gate has" >&2
    echo "      only the digest to go on and a rebuilt base will rebuild us" >&2
  fi
}

build_nvidia() {
  [ -n "${SIGNER_URL}" ] \
    || { echo "nvidia needs --signer-url: the kmod cannot be signed without it" >&2; exit 2; }
  if [ -z "${SIGNER_TOKEN_FILE}" ] || [ ! -r "${SIGNER_TOKEN_FILE}" ]; then
    echo "nvidia needs --signer-token-file pointing at a readable token" >&2
    exit 2
  fi

  # Checked HERE, not at the curl in phase 3. The signer's certificate is
  # self-signed on a VPC address and the build container carries the base
  # image's CA bundle, so an https signer with no cert to pin fails with
  # curl exit 60 -- roughly forty minutes in, after the kernel-devel fetch
  # and the akmod download. Two seconds is a better place to find out.
  case "${SIGNER_URL}" in
    https://*)
      if [ -z "${SIGNER_CA_FILE}" ] || [ ! -r "${SIGNER_CA_FILE}" ]; then
        echo "an https signer needs --signer-ca-file pointing at its TLS certificate;" >&2
        echo "it is self-signed, so no public CA vouches for it and the build" >&2
        echo "container cannot verify it without being handed the cert." >&2
        echo "(a plain-http test signer needs none)" >&2
        exit 2
      fi ;;
  esac
  podman image exists "${IMAGE}:${FEDORA_VERSION}" \
    || { echo "no ${IMAGE}:${FEDORA_VERSION}; build vanilla first" >&2; exit 2; }

  # Advisory only, and only meaningful on a machine that boots this image: a
  # cert that is not enrolled still builds, it just will not load at boot.
  if command -v mokutil >/dev/null && enrolled="$(mokutil --list-enrolled 2>/dev/null)"; then
    if [ -n "${enrolled}" ] && [ -r "${REPO}/system_files/etc/pki/pulsar/MOK.der" ]; then
      fp="$(openssl x509 -inform der -in "${REPO}/system_files/etc/pki/pulsar/MOK.der" \
              -noout -fingerprint -sha1 2>/dev/null | tr '[:upper:]' '[:lower:]' \
            | grep -oE '([0-9a-f]{2}:){19}[0-9a-f]{2}' || true)"
      if [ -n "${fp}" ] && ! grep -qiF "${fp}" <<<"${enrolled}"; then
        echo "NOTE: the shipped MOK.der is not enrolled here; the module will" >&2
        echo "      build and sign, but will not load under Secure Boot." >&2
      fi
    fi
  fi

  say "building ${IMAGE_NVIDIA}:${FEDORA_VERSION}"
  local -a tags=(-t "${IMAGE_NVIDIA}:${FEDORA_VERSION}" -t "${IMAGE_NVIDIA}:latest")
  [ -n "${VERSION}" ] && tags+=(-t "${IMAGE_NVIDIA}:${VERSION}")

  # The CA is always mounted, empty when there is none, so the Containerfile
  # tests one condition (is the file non-empty) rather than the build having
  # two shapes. It is a public certificate; the secret mount is only how a
  # host path gets in without joining the build context or a layer.
  local ca_src="${SIGNER_CA_FILE}"
  if [ -z "${ca_src}" ]; then ca_src="${WORK}/no-signer-ca"; : > "${ca_src}"; fi

  podman build \
    --file "${REPO}/Containerfile.nvidia" \
    --build-arg FEDORA_VERSION="${FEDORA_VERSION}" \
    --build-arg BASE_IMAGE="${IMAGE}" \
    --build-arg PULSAR_VERSION="${VERSION}" \
    --build-arg PULSAR_SIGNER_URL="${SIGNER_URL}" \
    --secret id=signer_token,src="${SIGNER_TOKEN_FILE}" \
    --secret id=signer_ca,src="${ca_src}" \
    "${tags[@]}" \
    "${REPO}"
}

# ---------------------------------------------------------------------------
# Rechunk. Without it every nightly costs clients ~2GB: podman build slices
# along Containerfile boundaries, --pull=newer moves the base most nights, and
# that cache-busts every derived layer. build-chunked-oci re-slices the FINAL
# filesystem into package-grouped chunks with stable boundaries, so identical
# content yields identical layers and a night where only the kernel moved
# costs roughly the kernel.
#
# --from names an image in containers-storage and takes NO transport prefix:
# the tool adds one itself, and writing it out double-prefixes into a parse
# error. When it cannot find the image there it pulls the name from a registry
# rather than failing -- which is why assert_content exists.
#
# The tool writes a plain OCI directory rather than back into
# containers-storage: a host podman older than the tool image's containers
# libraries cannot see what the newer one wrote, and the digest lands but the
# tag does not.
# ---------------------------------------------------------------------------
rechunk() {
  local name="$1" image="$2" layout="${WORK}/$3"
  say "rechunking ${image}"

  rm -rf "${layout:?}"
  mkdir -p "${layout}/blobs/sha256"
  printf '{"imageLayoutVersion":"1.0.0"}' > "${layout}/oci-layout"
  printf '{"schemaVersion":2,"manifests":[]}' > "${layout}/index.json"

  local -a run=(
    podman run --rm --privileged
    -v "${GRAPHROOT}:${GRAPHROOT_TARGET}"
    -v "${WORK}:${WORK_TARGET}"
    -v "${STORAGE_CONF}:/etc/containers/storage.conf:ro"
    "${image}:${FEDORA_VERSION}"
    rpm-ostree compose build-chunked-oci --bootc --format-version 1
    --max-layers 200
    --from "${image}:${FEDORA_VERSION}"
    --output "oci:${WORK_TARGET}/$3:build"
  )
  [ -n "${VERSION}" ] && run+=(--label "org.opencontainers.image.version=${VERSION}")
  # The commit this was built from, on both variants: the first link from a
  # digest back to its source, and what the nightly gate diffs against. A
  # dirty tree says so -- `<sha>-dirty` is not a commit, and the gate reads
  # an unknown commit as "cannot tell" and builds.
  run+=(--label "org.opencontainers.image.revision=${REVISION}")
  run+=(--label "org.opencontainers.image.source=${PULSAR_SOURCE_URL:-https://github.com/arclight-digital/pulsar}")
  run+=(--label "org.opencontainers.image.description=${PULSAR_DESCRIPTION}")
  # Vanilla only. The nvidia image derives from vanilla, not from silverblue,
  # so this label would name the wrong base there -- and the gate that reads it
  # reads it off the vanilla image anyway.
  if [ "${name}" = vanilla ]; then
    # Both or either: the gate compares the digest first because it is free,
    # and the input hash second because it is the one that answers.
    [ -n "${BASE_DIGEST}" ] \
      && run+=(--label "digital.arclight.pulsar.base-digest=${BASE_DIGEST}")
    [ -n "${BASE_INPUTHASH}" ] \
      && run+=(--label "digital.arclight.pulsar.base-inputhash=${BASE_INPUTHASH}")
    # From nightly.sh, which read the add-on repos to decide this build was
    # needed. Absent when it could not, so the next night asks again.
    [ -n "${PULSAR_ADDONS_HASH:-}" ] \
      && run+=(--label "digital.arclight.pulsar.addons-hash=${PULSAR_ADDONS_HASH}")
    # the pulsar-base it was built on, which the gate assembles commits on
    [ -n "${BASE_IMAGE_REF}" ] \
      && run+=(--label "digital.arclight.pulsar.base-image=${BASE_IMAGE_REF}")
  fi

  # --previous-build pins the layer plan to what clients already run. The
  # first chunked build has no previous, and a registry that does not answer
  # is not a build failure -- it costs one full download, once.
  "${run[@]}" --previous-build "docker://${image}:latest" \
    || { echo "no usable previous build; chunking from a fresh plan" >&2; "${run[@]}"; }

  jq -r '"chunked '"${name}"': \(.Layers | length) layers"' \
    <(skopeo inspect "oci:${layout}:build")
}

# ---------------------------------------------------------------------------
# The version LABEL proves nothing about the CONTENT: it is written here, onto
# whatever the tool read, so it matched even on nights --from was pulling the
# published image instead of this build. /usr/lib/os-release carries what the
# Containerfile baked in, so it is the source speaking for itself. Read out of
# the layout's own blobs, which are already on disk.
# ---------------------------------------------------------------------------
#
# Reading it back is not a plain tar extract. In a bootc chunked layer every
# file under /usr is a tar HARDLINK to the ostree object that holds the bytes:
#
#   hrw-r--r-- 0/0  0  usr/lib/os-release link to sysroot/ostree/repo/objects/20/bfc2...file
#
# The named entry is zero-length, so extracting the path yields nothing at all.
# The content lives at the object path, and tar requires a hardlink's target to
# appear earlier in the SAME archive -- so the object is always in the same
# blob, and resolving it costs no extra pass.
assert_content() {
  local name="$1" layout="${WORK}/$2" osr="" b line
  [ -n "${VERSION}" ] || { echo "no --version; skipping the content assertion" >&2; return 0; }

  for b in "${layout}/blobs/sha256/"*; do
    line="$(tar -tvf "${b}" 2>/dev/null | grep -Em1 ' usr/lib/os-release( link to .*)?$' || true)"
    [ -n "${line}" ] || continue
    case "${line}" in
      # bootc/ostree: follow the hardlink to the object holding the bytes
      *' link to '*) osr="$(tar -xOf "${b}" "${line#* link to }" 2>/dev/null || true)" ;;
      # a plain layer, where the path is the content
      *)             osr="$(tar -xOf "${b}" --wildcards '*usr/lib/os-release' 2>/dev/null || true)" ;;
    esac
    [ -n "${osr}" ] && break
  done

  # "the check could not run" and "the image is wrong" are different failures
  # and must not share a message. Conflating them is how a broken assertion
  # reports itself as stale content and sends you looking at the rechunk.
  if [ -z "${osr}" ]; then
    echo "could not read /usr/lib/os-release out of the chunked ${name} layout." >&2
    echo "That is this CHECK failing rather than the image; nothing is pushed" >&2
    echo "either way, but fix the check, not the build." >&2
    exit 1
  fi
  # a here-string: `printf | grep -q` under pipefail can SIGPIPE printf
  # after the match and read as a mismatch (commit 0628ec6a, in the shell
  # flatpak-defaults)
  if ! grep -q "^VERSION=\"${VERSION}\"" <<<"${osr}"; then
    echo "chunked ${name} holds $(printf '%s' "${osr}" | grep '^VERSION=' || echo '<none>')," >&2
    echo "not ${VERSION} -- the rechunk did not read this build" >&2
    exit 1
  fi
  echo "chunked ${name} content confirmed: ${VERSION}"
}

# Is the version tag still free?
#
# 44 and latest are MEANT to move; the version tag is the one that promises it
# will not. That promise was broken on 2026-08-07: two runs computed the same
# tag and the second overwrote the first, which is only discoverable afterwards
# by noticing two deployments carrying one version string. The image someone
# already booted is then reachable only by a digest nobody wrote down.
#
# "Could not check" counts as NOT free. A guard that passes when it cannot see
# is the same silent fallback that caused this, one layer up.
version_tag_is_free() {
  local ref="$1" probe rc=0
  probe="$(skopeo inspect --raw "docker://${ref}" 2>&1)" || rc=$?
  if [ "${rc}" -eq 0 ]; then
    echo "${ref} already exists in the registry" >&2
    return 1
  fi
  grep -qiE 'manifest unknown|MANIFEST_UNKNOWN|NAME_UNKNOWN|repository name not known' <<<"${probe}" \
    && return 0
  echo "could not tell whether ${ref} exists:" >&2
  printf '%s\n' "${probe}" >&2
  return 1
}

# The VERSION TAG ONLY. :latest and :<fedora> move in promote(), once every
# variant that will ship has been built, checked and pushed.
#
# They used to move here, per variant, and vanilla's moved before nvidia had
# even started building: a night whose nvidia half then failed left the two
# :latest tags on different versions, with nothing saying so. From 2026-10 a
# failure anywhere held both back. Since 2026-11-11 an nvidia failure holds
# back nvidia ALONE, and says so: vanilla ships, nvidia machines stay on the
# last nvidia image that built, and the reason goes in ${WORK}/nvidia-held
# for the night to carry to the gate, the changelog and the alert. A kernel
# the driver cannot compile against is a week of nvidia nights failing until
# rpmfusion catches up, and holding every vanilla machine back for that week
# fixes nothing for nvidia. A vanilla failure still ships nothing: nvidia
# derives from it.
push() {
  local image="$1" layout="${WORK}/$2"
  say "pushing ${image}:${VERSION}"
  # Checked before the tag is written: the version tag is the one thing here
  # that promises not to move.
  if [ -n "${VERSION}" ]; then
    if [ "${ALLOW_EXISTING_VERSION}" = yes ]; then
      say "--allow-existing-version: not checking ${image}:${VERSION}"
    elif ! version_tag_is_free "${image}:${VERSION}"; then
      echo "refusing to publish ${image}:${VERSION}" >&2
      echo "re-run to get the next number, or pass --allow-existing-version" >&2
      echo "if replacing it is genuinely what you want" >&2
      exit 1
    fi
  fi
  # skopeo copies the already-compressed blobs verbatim; a podman pull/push
  # round trip recompressed ~200 layers for nothing.
  skopeo copy --digestfile "${WORK}/digest-$2" \
    "oci:${layout}:build" "docker://${image}:${VERSION}"
  echo "${image} digest: $(cat "${WORK}/digest-$2")"
}

# Move :<fedora> and :latest onto what push() published. The registry already
# holds every blob by now, so these are manifest writes, seconds each, and
# the digest cannot differ from the version tag's: it is the same layout.
promote() {
  local image="$1" layout="${WORK}/$2" t
  for t in "${FEDORA_VERSION}" latest; do
    skopeo copy --digestfile "${WORK}/digest-$2" \
      "oci:${layout}:build" "docker://${image}:${t}"
  done
  echo "${image}:latest -> $(cat "${WORK}/digest-$2")"
}

# One variant after its build, in two halves. The rechunk is its own half
# because it is the one step that must not overlap anything: see below.
process_rechunk() {
  [ "${DO_RECHUNK}" = yes ] || return 0
  rechunk "$1" "$2" "$3"
}

process_ship() {
  local name="$1" image="$2" slot="$3"
  [ "${DO_RECHUNK}" = yes ] || return 0
  if [ "${DO_VERIFY}" = yes ]; then
    assert_content "${name}" "${slot}"
    say "checking modes and ownership across the ${name} rechunk"
    "${REPO}/scripts/diff-chunk-metadata.sh" "${image}:${FEDORA_VERSION}" "${WORK}/${slot}" build
  fi
  [ "${DO_PUSH}" = yes ] && push "${image}" "${slot}"
  return 0
}

# ---------------------------------------------------------------------------
# VANILLA SHIPS WHILE NVIDIA BUILDS. The nvidia build is CPU: the akmod
# compile is most of it. Vanilla's checks and push are disk and network: an
# os-release read across two hundred blobs, a podman export diffed against
# the layout, several GB uploaded. Run one after the other they cost their
# sum; side by side, roughly the longer of the two.
#
# THE RECHUNK STAYS SERIAL. It runs rpm-ostree in a container against this
# same podman store, with a runroot of its own, and a second process building
# into that store at the same moment would be two owners of one set of
# overlay mounts. Everything after the rechunk reads the finished OCI layout
# or goes through the host's own podman, which locks against a concurrent
# build the way it always has.
#
# Vanilla's half logs to a file, printed whole when it is done, so the nvidia
# build's log is not interleaved line by line with an upload.
# ---------------------------------------------------------------------------
SHIP_PID=""
SHIP_LOG="${WORK}/vanilla-ship.log"
trap '[ -n "${SHIP_PID}" ] && kill "${SHIP_PID}" 2>/dev/null; true' EXIT

finish_vanilla_ship() {
  [ -n "${SHIP_PID}" ] || return 0
  local rc=0
  wait "${SHIP_PID}" || rc=$?
  SHIP_PID=""
  say "vanilla checks and push, which ran alongside the nvidia build:"
  cat "${SHIP_LOG}"
  [ "${rc}" -eq 0 ] || { echo "vanilla failed its checks or its push (exit ${rc})" >&2; exit "${rc}"; }
}

# ---------------------------------------------------------------------------
# --promote-only: the second half of a gated night. Nothing is built; the
# layouts the first half left are checked to be the build that was gated,
# then promoted exactly as an ungated night promotes them.
# ---------------------------------------------------------------------------
promote_only() {
  local -a slots=()
  { [ "${VARIANT}" = vanilla ] || [ "${VARIANT}" = all ]; } && slots+=(vanilla)
  if [ "${VARIANT}" = all ] && [ -s "${WORK}/nvidia-held" ]; then
    say "nvidia was held back on this build ($(cat "${WORK}/nvidia-held")); promoting vanilla alone"
  elif [ "${VARIANT}" = nvidia ] || [ "${VARIANT}" = all ]; then
    slots+=(nvidia)
  fi
  local slot image want got
  # Every check before any promotion: a refusal after vanilla had moved would
  # be the split release this exists to prevent.
  for slot in "${slots[@]}"; do
    [ -f "${WORK}/${slot}/index.json" ] \
      || { echo "no ${slot} layout in ${WORK}: nothing was built here to promote" >&2; exit 1; }
    [ -s "${WORK}/digest-${slot}" ] \
      || { echo "no digest-${slot} in ${WORK}: the ${slot} version tag was never pushed" >&2; exit 1; }
    assert_content "${slot}" "${slot}"
    want="$(cat "${WORK}/digest-${slot}")"
    got="sha256:$(skopeo inspect --raw "oci:${WORK}/${slot}:build" | sha256sum | cut -d' ' -f1)"
    if [ "${got}" != "${want}" ]; then
      echo "the ${slot} layout is ${got}, but ${want} is what was pushed and gated" >&2
      echo "refusing to promote something other than what was checked" >&2
      exit 1
    fi
  done
  if [ "${NO_FLOATING_TAGS}" = yes ]; then
    say "--no-floating-tags: nothing floating to promote for ${VERSION}"
    return 0
  fi
  say "promoting ${VERSION} to :${FEDORA_VERSION} and :latest"
  for slot in "${slots[@]}"; do
    image="${IMAGE}"; [ "${slot}" = nvidia ] && image="${IMAGE_NVIDIA}"
    promote "${image}" "${slot}"
  done
}

if [ "${PROMOTE_ONLY}" = yes ]; then
  promote_only
  exit 0
fi

# NVIDIA HELD BACK. Only with --variant all: asked for nvidia alone, a failure
# is the run failing, as ever. The digest goes first, so nothing downstream
# (publish.sh, the builder's built.json) can mistake a stale or half-pushed
# one for tonight's.
# $1 is the reason, for anyone: it reaches the changelog and nvidia machines'
# `pulsar update --check`. $2 is the detail, for the log.
NVIDIA_HELD=""
hold_nvidia() {
  NVIDIA_HELD="$1"
  rm -f "${WORK}/digest-nvidia"
  mkdir -p "${WORK}"
  printf '%s\n' "${NVIDIA_HELD}" > "${WORK}/nvidia-held"
  say "nvidia HELD BACK: ${NVIDIA_HELD} (${2})"
  echo "vanilla ships alone; nvidia machines stay on the last nvidia image that built"
}
# Runs one half of the nvidia work in a subshell with errexit ON, and leaves
# its status in NVIDIA_RC. Call it as a plain statement and read NVIDIA_RC:
# called in an if or behind || -- or returning its status to one -- bash runs
# everything inside with errexit OFF, even under an explicit set -e, and a
# failed podman build would carry on to the next line. 2 is a usage or
# configuration error and stops the run.
NVIDIA_RC=0
nvidia_step() {
  set +e
  ( set -e; "$@" )
  NVIDIA_RC=$?
  set -e
  [ "${NVIDIA_RC}" -ne 2 ] || exit 2
}
# Whatever an earlier run left in a persistent --work does not describe
# tonight. Removed before anything is built, so a failure anywhere below
# cannot leave yesterday's nvidia digest looking like tonight's.
if [ "${VARIANT}" = nvidia ] || [ "${VARIANT}" = all ]; then
  rm -f "${WORK}/digest-nvidia" "${WORK}/nvidia-held"
fi

# No note_space in here: it records the low-water mark in globals, and this
# runs in nvidia_step's subshell, which would keep them to itself. The
# callers measure after it; the rechunked layout is still on disk then.
nvidia_ship() {
  process_rechunk nvidia "${IMAGE_NVIDIA}" nvidia
  process_ship nvidia "${IMAGE_NVIDIA}" nvidia
}

check_space
note_space "start"
render_wallpapers
if [ "${VARIANT}" = vanilla ] || [ "${VARIANT}" = all ]; then
  build_vanilla
  note_space "the vanilla build"
  process_rechunk vanilla "${IMAGE}" vanilla
  note_space "the vanilla rechunk"
  if [ "${VARIANT}" = all ]; then
    process_ship vanilla "${IMAGE}" vanilla > "${SHIP_LOG}" 2>&1 &
    SHIP_PID=$!
  else
    process_ship vanilla "${IMAGE}" vanilla
  fi
fi
if [ "${VARIANT}" = nvidia ]; then
  build_nvidia
  note_space "the nvidia build"
  nvidia_ship
  note_space "the nvidia rechunk"
elif [ "${VARIANT}" = all ]; then
  nvidia_step build_nvidia
  if [ "${NVIDIA_RC}" -eq 0 ]; then
    note_space "the nvidia build"
  else
    hold_nvidia "the nvidia image did not build" "exit ${NVIDIA_RC}; the build log above says why"
  fi
  # Before the nvidia rechunk, not after: vanilla's metadata check runs a
  # podman export, and the rechunk is the step nothing may overlap. A vanilla
  # failure here still ends the run: nvidia derives from it.
  finish_vanilla_ship
  if [ -z "${NVIDIA_HELD}" ]; then
    nvidia_step nvidia_ship
    note_space "the nvidia rechunk"
    [ "${NVIDIA_RC}" -eq 0 ] \
      || hold_nvidia "the nvidia image failed its checks or its upload" "its rechunk, content checks or push exited ${NVIDIA_RC}"
  fi
fi
finish_vanilla_ship

# Only now, with every variant built, checked and pushed under its version.
if [ "${DO_PUSH}" = yes ]; then
  if [ "${NO_FLOATING_TAGS}" = yes ]; then
    say "--no-floating-tags: :${FEDORA_VERSION} and :latest stay where they are"
  else
    say "promoting ${VERSION} to :${FEDORA_VERSION} and :latest"
    { [ "${VARIANT}" = vanilla ] || [ "${VARIANT}" = all ]; } && promote "${IMAGE}" vanilla
    if [ -n "${NVIDIA_HELD}" ]; then
      say "nvidia held back: ${IMAGE_NVIDIA}:latest stays on the last nvidia image that built"
    elif [ "${VARIANT}" = nvidia ] || [ "${VARIANT}" = all ]; then
      promote "${IMAGE_NVIDIA}" nvidia
    fi
  fi
fi
report_space

echo
echo "built:"
podman images --format '  {{.Repository}}:{{.Tag}}  {{.Size}}' \
  --filter reference="${IMAGE}*" --filter reference="${IMAGE_NVIDIA}*" | sort -u
if [ "${DO_PUSH}" != yes ]; then
  echo
  echo "Not pushed. To boot one of these locally:"
  echo "  bootc switch --transport containers-storage ${IMAGE_NVIDIA}:latest"
fi

if [ -n "${NVIDIA_HELD}" ]; then
  echo
  echo "nvidia: held back: ${NVIDIA_HELD}"
  exit 4
fi
