#!/usr/bin/env bash
# Publish what the build produced: SBOMs, the changelog, the site.
#
# scripts/build.sh makes and pushes the images. Everything downstream of that
# push lives here -- describing what is in them, diffing that against last
# night, and updating the page that tells people about it.
#
# This runs on the BUILDER, not on a control host, and that is a constraint
# rather than a preference: rpm-sbom reads the RPM database out of the
# image, and the manifest card is a transcript of the image's own baked
# manifest. Both need the images in local podman storage. A host without them
# would have to pull ~17GB back down to do work the builder can do for free.
#
# One implementation, wherever it runs. scripts/nightly.sh calls this on the
# build host, and a workstation can call it directly -- the same code, so the
# site cannot say something the registry does not. The repo
# has already paid for the other arrangement once: the local build script and
# the inline CI pipeline drifted until a bug that shipped stale content for
# weeks could not reproduce locally at all.
#
#   scripts/publish.sh --version 44.20260806.3 --dry-run
#   scripts/publish.sh --version 44.20260806.3 --prev-digest sha256:... --branch main
#
# Options:
#   --version TAG        the build being published. Required.
#   --image NAME         vanilla image        (default: $IMAGE)
#   --image-nvidia NAME  nvidia image         (default: $IMAGE_NVIDIA)
#   --digest-vanilla D   published digest; defaults to what build.sh recorded
#   --digest-nvidia D    in --work, so the normal case passes neither
#   --prev-digest D      the :latest digest from BEFORE the push -- see below
#   --work DIR           where build.sh left its digest files and layouts
#   --branch NAME        the site repo's branch to commit to (default:
#                        $GITHUB_REF_NAME, else main)
#   --site-repo URL      the site's repo (default: $PULSAR_SITE_REPO, else
#                        https://github.com/arclight-digital/pulsar-site.git)
#   --git-token-file P   token for the site commit, if the checkout has no
#                        credentials of its own
#   --no-promote         this build is not the published one. Per-build R2 keys
#                        are still written -- they describe a real image that
#                        was really pushed -- but none of the moving pointers
#                        are, and there is no site commit. What a manual build
#                        wants: evidence, defining nothing. R2 also stops being
#                        mandatory under this flag, because the one reason it is
#                        mandatory is publish_site, which does not run.
#   --stage              a gated build, before its boot gate: everything a
#                        release publishes, but nothing that makes it the
#                        release. Per-build R2 keys are written, the moving
#                        pointers are not, and the site commit is pushed to
#                        the branch release/<version> instead of --branch.
#                        The build host, once the gate passes (or a person
#                        promotes it), copies the per-build keys onto the
#                        pointers and merges that branch. The builder is gone
#                        by then: this is the half that needs the images.
#   --dry-run            generate everything, publish nothing
#
# NVIDIA HELD BACK. When build.sh shipped vanilla alone (its exit 4), it left
# ${WORK}/nvidia-held with the reason and no digest-nvidia. This then
# describes vanilla alone: no nvidia SBOM, attachment or R2 keys, so
# nvidia-latest keeps describing the last nvidia image that built; the
# manifest card is read from vanilla; and the changelog carries
# held.nvidia, the reason, for the site and for nvidia machines to read.
#
# --prev-digest CANNOT BE RECOVERED HERE. It is `oras resolve ${IMAGE}:latest`
# while :latest still points at last night's build; by the time this runs the
# push has moved it. Whoever calls this must read it BEFORE calling build.sh
# and hand it over. It is provenance metadata on the changelog rather than its
# contents -- the diff baseline is the SBOM in R2 -- so getting it wrong is a
# changelog that cannot say what it diffed against, not an empty one.
#
# Environment:
#   R2_BUCKET                  where SBOMs and changelogs go
#   R2_ENDPOINT or R2_ACCOUNT_ID
#   AWS_ACCESS_KEY_ID / AWS_SECRET_ACCESS_KEY   R2 credentials, or
#   R2_CREDENTIALS_FILE        a file that sets them (the build host's idiom)
#   REGISTRY_AUTH_FILE         optional; authenticates both podman and oras
#
# Requires: jq, podman, oras, aws, git. The aws CLI is the one dependency that
# is not already on a build host -- it stays because it is the client this
# bucket is known to work with, including the checksum quirk below, and a
# hand-rolled SigV4 in the one place that writes the diff baseline is not a
# trade worth making.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
FEDORA_VERSION="${FEDORA_VERSION:-45}"

VERSION=""
IMAGE="${IMAGE:-}"
IMAGE_NVIDIA="${IMAGE_NVIDIA:-}"
DIGEST_VANILLA=""
DIGEST_NVIDIA=""
PREV_DIGEST="${PREV_DIGEST:-}"
WORK="${PULSAR_BUILD_WORK:-${XDG_CACHE_HOME:-${HOME}/.cache}/pulsar-build}"
BRANCH="${GITHUB_REF_NAME:-}"
SITE_REPO="${PULSAR_SITE_REPO:-https://github.com/arclight-digital/pulsar-site.git}"
GIT_TOKEN_FILE="${PULSAR_GIT_TOKEN_FILE:-}"
DRY_RUN=no
NO_PROMOTE=no
STAGE_ONLY=no

while [ $# -gt 0 ]; do
  case "$1" in
    --version)        VERSION="${2:?}"; shift ;;
    --image)          IMAGE="${2:?}"; shift ;;
    --image-nvidia)   IMAGE_NVIDIA="${2:?}"; shift ;;
    --digest-vanilla) DIGEST_VANILLA="${2:?}"; shift ;;
    --digest-nvidia)  DIGEST_NVIDIA="${2:?}"; shift ;;
    --prev-digest)    PREV_DIGEST="${2:-}"; shift ;;
    --work)           WORK="${2:?}"; shift ;;
    --branch)         BRANCH="${2:?}"; shift ;;
    --site-repo)      SITE_REPO="${2:?}"; shift ;;
    --git-token-file) GIT_TOKEN_FILE="${2:?}"; shift ;;
    --dry-run)        DRY_RUN=yes ;;
    --no-promote)     NO_PROMOTE=yes ;;
    --stage)          STAGE_ONLY=yes ;;
    # From the header rather than a line range: '2,55p' stopped one line short
    # of the end, and every edit to the comment above moved the boundary again.
    -h|--help)        awk 'NR>1 && /^#/{sub(/^# ?/,""); print; next} NR>1{exit}' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

say()  { printf '\n==> %s\n' "$*"; }
die()  { echo "publish: $*" >&2; exit 1; }

[ "${NO_PROMOTE}" = no ] || [ "${STAGE_ONLY}" = no ] \
  || die "--stage and --no-promote are different answers to one question; pass one"

[ -n "${VERSION}" ]      || die "--version is required"
[ -n "${IMAGE}" ]        || die "--image (or \$IMAGE) is required"
[ -n "${IMAGE_NVIDIA}" ] || die "--image-nvidia (or \$IMAGE_NVIDIA) is required"

for tool in jq podman git; do
  command -v "${tool}" >/dev/null || die "missing: ${tool}"
done
# Only the publishing half needs these, so a dry run works on a workstation
# that has neither -- which is the point of having a dry run.
if [ "${DRY_RUN}" != yes ]; then
  command -v oras >/dev/null || die "missing: oras (attaches the SBOMs to the images)"
  # aws is required to PROMOTE, which is the only thing that must not half
  # happen. Under --no-promote the uploads are already best-effort -- the
  # credentials may legitimately be absent -- so demanding the client here would
  # refuse a build for lack of a tool it may never need. publish_r2 checks again
  # at the point of use and says what it skipped.
  if [ "${NO_PROMOTE}" = no ]; then
    command -v aws >/dev/null || die "missing: aws (the R2 client; install awscli or pass --dry-run)"
  fi
fi

# build.sh writes these next to its OCI layouts. Reading them rather than
# taking them as arguments keeps the normal call short, and keeps the digest
# that was PUSHED as the one thing anything downstream refers to.
[ -n "${DIGEST_VANILLA}" ] || DIGEST_VANILLA="$(cat "${WORK}/digest-vanilla" 2>/dev/null || true)"
[ -n "${DIGEST_NVIDIA}" ]  || DIGEST_NVIDIA="$(cat "${WORK}/digest-nvidia" 2>/dev/null || true)"
[ -n "${DIGEST_VANILLA}" ] || die "no vanilla digest: pass --digest-vanilla or point --work at the build"
# A hold counts only with no nvidia digest: build.sh removes the digest when it
# holds, so a digest beside a hold file is a hand-run publish of something
# else, and the digest wins.
NVIDIA_HELD=""
if [ -z "${DIGEST_NVIDIA}" ] && [ -s "${WORK}/nvidia-held" ]; then
  NVIDIA_HELD="$(head -n1 "${WORK}/nvidia-held")"
  say "nvidia held back: ${NVIDIA_HELD}"
  echo "describing vanilla alone; nvidia-latest stays on the last nvidia image that built"
fi
[ -n "${DIGEST_NVIDIA}" ] || [ -n "${NVIDIA_HELD}" ] \
  || die "no nvidia digest: pass --digest-nvidia or point --work at the build"

# oras and podman disagree about where credentials live -- podman writes
# $XDG_RUNTIME_DIR/containers/auth.json, oras reads ~/.docker/config.json.
# REGISTRY_AUTH_FILE is the one variable that can point both at the same file.
ORAS_AUTH=()
if [ -n "${REGISTRY_AUTH_FILE:-}" ]; then
  # Absolute on purpose: attach_sboms runs oras from inside ${STAGE}, and a
  # relative auth path would quietly resolve against the staging directory and
  # fail to authenticate rather than fail to be found.
  case "${REGISTRY_AUTH_FILE}" in
    /*) ORAS_AUTH=(--registry-config "${REGISTRY_AUTH_FILE}") ;;
    *)  ORAS_AUTH=(--registry-config "${PWD}/${REGISTRY_AUTH_FILE}") ;;
  esac
fi

# The build host hands R2 credentials over as a FILE, matching the idiom the
# signer token already uses: a secret in a root-owned 0600 file is not in the
# environment of every child process this spawns, and there are a lot of them.
# Sourced with `set -a` because that is the shape of the file -- systemd's
# EnvironmentFile, same as /etc/pulsar/build.env itself. Anything already in
# the environment wins, so a runner that exports the keys directly still works.
if [ -n "${R2_CREDENTIALS_FILE:-}" ] && [ -z "${AWS_ACCESS_KEY_ID:-}" ]; then
  [ -r "${R2_CREDENTIALS_FILE}" ] || die "cannot read ${R2_CREDENTIALS_FILE}"
  set -a
  # shellcheck source=/dev/null  # a runtime credentials file, never in the repo
  . "${R2_CREDENTIALS_FILE}"
  set +a
  # The build host spells them R2_* precisely so the file cannot leak ambient
  # AWS_* names into anything that sources it casually -- Spaces speaks S3
  # too, and the wrong ambient key uploads to the wrong store. The mapping to
  # the names the aws cli wants happens here, in the one scope that talks to
  # R2. A file that sets AWS_* directly still works: it wins above.
  export AWS_ACCESS_KEY_ID="${AWS_ACCESS_KEY_ID:-${R2_ACCESS_KEY_ID:-}}"
  export AWS_SECRET_ACCESS_KEY="${AWS_SECRET_ACCESS_KEY:-${R2_SECRET_ACCESS_KEY:-}}"
fi

R2_ENDPOINT="${R2_ENDPOINT:-${R2_ACCOUNT_ID:+https://${R2_ACCOUNT_ID}.r2.cloudflarestorage.com}}"
export AWS_DEFAULT_REGION="${AWS_DEFAULT_REGION:-auto}"
# AWS CLI v2 sends checksum headers R2 has historically rejected.
export AWS_REQUEST_CHECKSUM_CALCULATION="${AWS_REQUEST_CHECKSUM_CALCULATION:-when_required}"

# The client is part of "configured": without it every upload below would fail
# one at a time with command-not-found rather than in one place with a reason.
have_r2() {
  command -v aws >/dev/null \
    && [ -n "${R2_ENDPOINT}" ] && [ -n "${R2_BUCKET:-}" ] && [ -n "${AWS_ACCESS_KEY_ID:-}" ]
}

# Staging lives outside the repo on purpose: publish_site does a hard reset,
# and generated inputs sitting in the worktree would be a reset away from
# being lost or, worse, committed.
STAGE="${WORK}/publish"
rm -rf "${STAGE:?}"
mkdir -p "${STAGE}"

CRED=""
cleanup() { [ -n "${CRED}" ] && rm -f "${CRED}"; return 0; }
trap cleanup EXIT

# ---------------------------------------------------------------------------
# What is in the images.
#
# An SBOM proves WHAT IS IN an image. It is the one piece of the paper trail
# every image carries: the GitHub attestations stopped when the build left
# Actions. Images are signed with Pulsar's cosign release key on the build
# host after the boot gate (docs/SIGNING.md). The signature says who built
# the blob; this says what the blob holds.
#
# Scanned from LOCAL STORAGE, not by pulling the published digest back down.
# The two are the same package set: the rechunk only re-slices layers, and
# build.sh asserts the chunked image carries this build's os-release and that
# no mode or owner moved across the round trip before it pushes anything. So
# the local RPM database is the pushed image's RPM database, and re-fetching
# 17GB to learn that again is work with no product.
#
# Not syft, which is the obvious tool: it scans an image by squashing and
# indexing every layer, which on this image needs more than 16GB. Measured --
# the OOM killer logged 16.7GB against a 16GB cap with every cataloger but the
# RPM one disabled, because the cost is the layer indexing that happens before
# any cataloger runs. rpm-sbom reads the database the image already carries
# and produces the same 1790 packages in half a second.
#
# rpm-sbom is rust/rpm-sbom, a program the image ships at
# /usr/libexec/pulsar/rpm-sbom (`pulsar sbom` runs it); this checkout has no
# build of it. It is copied out of the vanilla image it is about to describe
# and run here, beside the images: it asks podman for each one's digest and
# runs rpm -qa inside it, with no network. nvidia is built FROM vanilla, so
# the two carry the same build of it.
# ---------------------------------------------------------------------------
generate_sboms() {
  say "generating SBOMs"
  local sbom="${STAGE}/rpm-sbom"
  podman run --rm --network=none "${IMAGE}:${FEDORA_VERSION}" \
    cat /usr/libexec/pulsar/rpm-sbom > "${sbom}" \
    || die "could not copy /usr/libexec/pulsar/rpm-sbom out of ${IMAGE}:${FEDORA_VERSION}"
  chmod 0755 "${sbom}"
  "${sbom}" "${IMAGE}:${FEDORA_VERSION}"        > "${STAGE}/sbom-vanilla.spdx.json"
  local f n
  if [ -n "${NVIDIA_HELD}" ]; then
    n=$(jq '[.packages[] | select(.versionInfo)] | length' "${STAGE}/sbom-vanilla.spdx.json")
    echo "sbom-vanilla: ${n} packages (nvidia held back: no nvidia SBOM)"
    [ "${n}" -gt 100 ] || die "sbom-vanilla has only ${n} packages; the SBOM is not usable"
    return 0
  fi
  "${sbom}" "${IMAGE_NVIDIA}:${FEDORA_VERSION}" > "${STAGE}/sbom-nvidia.spdx.json"

  for f in sbom-vanilla sbom-nvidia; do
    n=$(jq '[.packages[] | select(.versionInfo)] | length' "${STAGE}/${f}.spdx.json")
    echo "${f}: ${n} packages"
    [ "${n}" -gt 100 ] || die "${f} has only ${n} packages; the SBOM is not usable"
  done

  # The nvidia image derives from vanilla, so it can never legitimately carry
  # fewer packages. If it does, the wrong image was inspected.
  local v
  v=$(jq '.packages | length' "${STAGE}/sbom-vanilla.spdx.json")
  n=$(jq '.packages | length' "${STAGE}/sbom-nvidia.spdx.json")
  [ "${n}" -ge "${v}" ] || die "nvidia (${n}) has fewer packages than vanilla (${v})"
}

# Attached to the images themselves, so an SBOM travels with the thing it
# describes and anyone can fetch it with `oras discover`. R2 gets a copy too,
# but the registry copy is the authoritative one.
attach_sboms() {
  if [ "${DRY_RUN}" = yes ]; then
    echo "dry run: would attach both SBOMs as OCI referrers"
    return 0
  fi
  say "attaching SBOMs as OCI referrers"
  # Run from ${STAGE} with BARE filenames. oras refuses an absolute path
  # outright, but the refusal is the lesser reason to avoid one: oras records
  # whatever path it is handed as the layer's org.opencontainers.image.title,
  # so an absolute path would publish this build host's directory layout --
  # /var/mnt/pulsar-build/publish/... -- into the metadata of a public
  # artifact. What a consumer running `oras discover` should see is
  # sbom-vanilla.spdx.json.
  #
  # Not --disable-path-validation. That would silence the error and ship the
  # leak, which is the wrong half of the problem to fix.
  ( cd "${STAGE}" && oras attach "${ORAS_AUTH[@]}" \
      --artifact-type application/spdx+json \
      "${IMAGE}@${DIGEST_VANILLA}" \
      "sbom-vanilla.spdx.json:application/spdx+json" )
  [ -z "${NVIDIA_HELD}" ] || return 0
  ( cd "${STAGE}" && oras attach "${ORAS_AUTH[@]}" \
      --artifact-type application/spdx+json \
      "${IMAGE_NVIDIA}@${DIGEST_NVIDIA}" \
      "sbom-nvidia.spdx.json:application/spdx+json" )
}

# ---------------------------------------------------------------------------
# What changed since last night.
#
# The baseline comes from R2's stable key, NOT from discovering the previous
# image's SBOM referrer. `oras discover` has changed its JSON shape between
# releases (manifests[] vs referrers[], --output vs --format), and a changelog
# that silently empties itself when a tool updates is worse than none.
# ---------------------------------------------------------------------------
build_changelog() {
  say "diffing against last night"
  local baseline=false

  if have_r2; then
    # Only "there is no SBOM there yet" makes a baseline. Any other failure
    # (R2 down a moment, a timeout) is tried again for about two and a half
    # minutes, then stops the night: a baseline published by mistake replaced
    # the changelog with all zeros. (A gated night runs this staged, before
    # anything is released, so stopping holds the release back.)
    local try err
    for try in 1 2 3 4 5; do
      if err=$(aws s3 cp "s3://${R2_BUCKET}/pulsar/sbom/vanilla-latest.spdx.json" "${STAGE}/prev.spdx.json" \
          --endpoint-url "${R2_ENDPOINT}" 2>&1 >/dev/null); then
        break
      fi
      case "${err}" in
        *"(404)"*|*NoSuchKey*|*"Not Found"*) baseline=true; break ;;
      esac
      [ "${try}" -lt 5 ] || die "could not read last night's SBOM from R2: ${err##*$'\n'}"
      sleep "$((try * 15))"
    done
  else
    echo "no R2 credentials; there is nothing to diff against" >&2
    baseline=true
  fi

  if [ "${baseline}" = true ]; then
    echo "emitting a baseline changelog"
    jq -n --arg g "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
          --arg to "${IMAGE}@${DIGEST_VANILLA}" '{
      generated: $g, baseline: true,
      from: {ref: "", digest: ""}, to: {ref: $to, digest: ""},
      summary: {added:0, removed:0, upgraded:0, downgraded:0, changed:0},
      added: [], removed: [], changed: []
    }' > "${STAGE}/changelog.json"
  else
    # Runs inside Fedora on purpose: the direction of a version change is
    # decided by rpmdev-vercmp, which implements real RPM ordering (epochs,
    # tildes, carets). GNU sort -V gets those wrong, and an "upgraded" label
    # that is actually a downgrade is a lie.
    #
    # The script is COPIED into the stage rather than the repo being mounted:
    # a :z relabel on somebody's checkout to run one diff is more than this
    # needs to touch.
    cp "${REPO}/scripts/sbom-changelog.sh" "${STAGE}/sbom-changelog.sh"
    podman run --rm -v "${STAGE}:/w:z" -w /w \
      -e FROM_REF="${PREV_DIGEST:+${IMAGE}@${PREV_DIGEST}}" \
      -e TO_REF="${IMAGE}@${DIGEST_VANILLA}" \
      -e FROM_DIGEST="${PREV_DIGEST}" \
      -e TO_DIGEST="${DIGEST_VANILLA}" \
      "registry.fedoraproject.org/fedora:${FEDORA_VERSION}" \
      bash -c 'dnf5 -y install jq rpmdevtools >/dev/null 2>&1 &&
               ./sbom-changelog.sh prev.spdx.json sbom-vanilla.spdx.json' \
      > "${STAGE}/changelog.json"
  fi

  # The one place a reader finds out why their nvidia machine did not move.
  if [ -n "${NVIDIA_HELD}" ]; then
    jq --arg r "${NVIDIA_HELD}" '.held = {nvidia: $r}' "${STAGE}/changelog.json" > "${STAGE}/changelog.held.json"
    mv "${STAGE}/changelog.held.json" "${STAGE}/changelog.json"
  fi

  jq '.summary' "${STAGE}/changelog.json"
  [ -n "${PREV_DIGEST}" ] || [ "${baseline}" = true ] \
    || echo "NOTE: no --prev-digest, so this changelog cannot name what it diffed against" >&2
  # Worth saying out loud, because the file looks identical either way: the
  # baseline read above is the PUBLISHED one, so on a build that is not being
  # promoted this diff is "what this build changes relative to what users are
  # running" -- useful, and not a release note.
  [ "${NO_PROMOTE}" = no ] \
    || echo "--no-promote: this diff is against the published build, not a release note"
}

# R2 is REQUIRED, not best-effort, and it must fail here rather than be
# skipped. Without a baseline to fetch, build_changelog emits an all-zeros
# baseline changelog -- and publish_site compares normalised content, so it
# would happily commit that over a real one and blank the published changelog.
# Dying at this point leaves the images pushed and the page untouched, which
# is the recoverable half. To run a nightly that deliberately publishes
# nothing, use PULSAR_PUBLISH=no; do not make this step optional.
#
# The requirement is conditional on exactly the reason above, not on the
# channel: --no-promote does not run publish_site, so there is nothing an
# all-zeros changelog could overwrite, and dying here would fail a manual build
# on its last step, an hour in, with the image already pushed -- the
# unrecoverable half of the same split. The SBOMs stay in the stage directory,
# where the operator who started the build can read them.
publish_r2() {
  if [ "${DRY_RUN}" = yes ]; then
    echo "dry run: would publish SBOMs and changelog for ${VERSION} to R2"
    return 0
  fi
  if ! have_r2; then
    [ "${NO_PROMOTE}" = yes ] || die "R2 is not configured: set R2_BUCKET, R2_ACCOUNT_ID (or
R2_ENDPOINT), and either AWS_ACCESS_KEY_ID/AWS_SECRET_ACCESS_KEY or
R2_CREDENTIALS_FILE pointing at a file that sets them. To skip publishing
entirely, do not call this script -- see PULSAR_PUBLISH in nightly.sh."
    echo "no R2 credentials and --no-promote: the SBOMs and changelog for" >&2
    echo "${VERSION} are in ${STAGE} and nothing was uploaded" >&2
    return 0
  fi

  say "publishing to R2"
  up() { aws s3 cp "${STAGE}/$1" "s3://${R2_BUCKET}/$2" --endpoint-url "${R2_ENDPOINT}"; }
  # Immutable, per-build copies first...
  # Every build, manual or scheduled, has its own version from one series,
  # so these keys are unique and need no separate prefix -- which also keeps them
  # inside the three prefixes buildd's artifact ingest will accept when
  # builders stop holding R2 credentials of their own.
  up sbom-vanilla.spdx.json "pulsar/sbom/${VERSION}-vanilla.spdx.json"
  [ -n "${NVIDIA_HELD}" ] \
    || up sbom-nvidia.spdx.json "pulsar/sbom/${VERSION}-nvidia.spdx.json"
  up changelog.json         "pulsar/changelog/${VERSION}.json"

  # ...then the moving pointers, which are what "published" means. A build that
  # is not the published one stops here: vanilla-latest.spdx.json in particular
  # is the baseline the next SCHEDULED build diffs against, and a debugging
  # build defining it would silently rewrite tomorrow's changelog.
  if [ "${NO_PROMOTE}" = yes ]; then
    say "--no-promote: changelog/latest.json and both -latest SBOMs untouched"
    return 0
  fi
  # Staged: the build host copies these same per-build keys onto the
  # pointers, in this order, when the build becomes the release.
  if [ "${STAGE_ONLY}" = yes ]; then
    say "--stage: the -latest pointers move when this build is released, not now"
    return 0
  fi

  # vanilla-latest.spdx.json is the key the NEXT nightly diffs against, so it
  # is written last: if anything above failed, the baseline still describes a
  # real published image.
  up changelog.json         "pulsar/changelog/latest.json"
  # Held back, nvidia-latest keeps describing the nvidia image machines run.
  [ -n "${NVIDIA_HELD}" ] \
    || up sbom-nvidia.spdx.json "pulsar/sbom/nvidia-latest.spdx.json"
  up sbom-vanilla.spdx.json "pulsar/sbom/vanilla-latest.spdx.json"
}

# ---------------------------------------------------------------------------
# The page.
#
# This step commits DATA, not markup, to the site's own repo (--site-repo). The
# site is an Astro project, and Astro reads src/data/*.json at build time to
# render the manifest card and the changelog list. Nothing here renders HTML.
#
# It also refreshes the site's upstream/: the files of THIS repo the site reads
# (its upstream.list names them -- brand marks, fonts, the wallpaper shader,
# docs/*.md), copied from this checkout, which is the source the image was just
# built from. So the page matches the published image, and never documents a
# feature a night before the image that has it.
#
# It used to. site/build.sh was a dependency-free shell script -- Cloudflare's
# builder had no jq -- so the fragments were pre-rendered here by
# render-changelog.sh and render-manifest.sh and spliced in with awk. The
# builder runs `npm run build` now and has node, so those three scripts and the
# committed .html fragments are gone; the JSON goes straight from here to the
# page. site/version.txt went with them: the hero's build chip reads
# manifest.version, so there is one fact instead of two that could disagree.
#
# Nothing schedules off a push to the site repo but Cloudflare's git
# integration, which builds and deploys it -- which is the point.
# ---------------------------------------------------------------------------
publish_site() {
  # The manifest card is a transcript of the image's own baked manifest, never
  # hand-written HTML wearing terminal chrome. Extracted once, out here,
  # because the render below may run more than once and this is the slow part.
  # nvidia's when it shipped: it is the superset, vanilla plus the driver.
  # Held back, the local nvidia image is an old one or none, so vanilla's.
  local card_image="${IMAGE_NVIDIA}"
  [ -z "${NVIDIA_HELD}" ] || card_image="${IMAGE}"
  say "extracting the shipped manifest"
  podman run --rm "${card_image}:${FEDORA_VERSION}" \
    cat /usr/share/pulsar/manifest.json > "${STAGE}/manifest.json"
  jq -e '.version' "${STAGE}/manifest.json" >/dev/null \
    || die "the image's manifest.json has no version; refusing to render it"

  if [ "${DRY_RUN}" = yes ]; then
    echo "dry run: staged ${STAGE}/changelog.json and ${STAGE}/manifest.json, committed nothing"
    return 0
  fi

  # An ephemeral builder's checkout has no credentials of its own. The token
  # goes into a 0600 file rather than into the remote URL, which git prints
  # back in error messages, or an http.extraheader, which is visible in ps.
  local SITE="${STAGE}/site"
  local -a cfg=(-C "${SITE}" -c user.name=pulsar-ci -c user.email=ci@arclight.build)
  if [ -n "${GIT_TOKEN_FILE}" ]; then
    CRED="${STAGE}/git-credentials"
    ( umask 077
      printf 'https://x-access-token:%s@github.com\n' "$(cat "${GIT_TOKEN_FILE}")" > "${CRED}" )
    cfg+=(-c "credential.helper=store --file=${CRED}")
  fi

  # SYNC FIRST, THEN COPY. This used to reconcile afterwards with
  # `git pull --rebase`, which was wrong twice over.
  #
  # The loud failure: both files are wholly REGENERATED each run, so a rebase
  # is a full-file rewrite with no common hunk. It conflicts whenever anything
  # else has touched them. There is nothing to rebase if the commit is built on
  # the tip to begin with.
  #
  # The quiet one, from when this step also rendered HTML: an image build takes
  # fifteen minutes, so by the time this runs the checkout can be several
  # commits stale -- INCLUDING the renderers themselves. Rendering with the
  # stale copy and rebasing silently reverted whatever had changed about the
  # output, and a commit that dropped a row from render-manifest.sh was undone
  # exactly that way, without complaint. Rendering has since moved into the
  # site build, so only the sync-first half of that lesson still applies here.
  publish() {
    if [ ! -d "${SITE}/.git" ]; then
      # the token's helper only when there is a token file: an empty
      # credential.helper= would switch off every helper the host has
      git ${CRED:+-c "credential.helper=store --file=${CRED}"} clone -q --depth=1 \
        --branch "${BRANCH}" "${SITE_REPO}" "${SITE}" || return 1
    fi
    git "${cfg[@]}" fetch -q --depth=1 origin "${BRANCH}" || return 1
    git "${cfg[@]}" reset -q --hard FETCH_HEAD           || return 1

    cp "${STAGE}/changelog.json" "${SITE}/src/data/changelog.json" || return 1
    cp "${STAGE}/manifest.json"  "${SITE}/src/data/manifest.json"  || return 1

    # upstream/: exactly what upstream.list names, from this checkout. Rebuilt
    # from empty, so a file dropped from the list (or from this repo) leaves.
    [ -s "${SITE}/upstream.list" ] || { echo "the site repo has no upstream.list" >&2; return 1; }
    rm -rf "${SITE}/upstream"
    local pat f n=0
    local -a files
    while IFS= read -r pat; do
      case "${pat}" in ''|'#'*) continue ;; esac
      # paths inside this repo only
      case "${pat}" in /*|*..*) echo "upstream.list: '${pat}' is not a path inside the OS repo" >&2; return 1 ;; esac
      mapfile -t files < <(cd "${REPO}" && compgen -G "${pat}" || true)
      # A plain path (no glob) must exist: one renamed or removed here would
      # otherwise drop out of upstream/ silently, and the site's own build
      # then fails or renders without it while Cloudflare keeps serving the
      # old deploy -- a stall with nothing in this log.
      case "${pat}" in
        *[*?[]*) ;;
        *) [ "${#files[@]}" -eq 1 ] || { echo "upstream.list: '${pat}' is not in the OS repo" >&2; return 1; } ;;
      esac
      for f in "${files[@]}"; do
        [ -f "${REPO}/${f}" ] || continue
        mkdir -p "${SITE}/upstream/$(dirname "${f}")"
        cp "${REPO}/${f}" "${SITE}/upstream/${f}" || return 1
        n=$((n + 1))
      done
    done < "${SITE}/upstream.list"
    [ "${n}" -gt 0 ] || { echo "upstream.list matched nothing in ${REPO}" >&2; return 1; }

    # The site's live sky recolors theme.frag per theme exactly as the
    # wallpapers are: these are the uniforms scripts/render-theme-wallpapers.py
    # renders with, for every theme, variant and look. Generated, not listed:
    # they come from the theme sources and the renderer, not from one file.
    # A failure keeps the last published copy -- a stale recolor for a night
    # beats a site build that cannot import the file.
    if ! python3 "${REPO}/scripts/render-theme-wallpapers.py" --uniforms "${SITE}/upstream/theme-uniforms.json" >/dev/null; then
      echo "could not export the theme uniforms; keeping the site's last copy" >&2
      git -C "${SITE}" show "HEAD:upstream/theme-uniforms.json" > "${SITE}/upstream/theme-uniforms.json" 2>/dev/null || true
    fi

    # Compare CONTENT, not the file. Every build stamps fresh timestamps and
    # digests, so a byte comparison always differs and would commit every
    # single night even when nothing in the image moved -- daily bot noise in
    # a hand-written history.
    local norm mnorm new old new_mf old_mf
    norm='del(.generated, .from, .to)'
    new=$(jq -S "${norm}" "${STAGE}/changelog.json")
    old=$(git -C "${SITE}" show "HEAD:src/data/changelog.json" 2>/dev/null | jq -S "${norm}" 2>/dev/null || echo "__none__")
    mnorm='del(.version, .built)'
    new_mf=$(jq -S "${mnorm}" "${STAGE}/manifest.json")
    old_mf=$(git -C "${SITE}" show "HEAD:src/data/manifest.json" 2>/dev/null | jq -S "${mnorm}" 2>/dev/null || echo "__none__")
    git "${cfg[@]}" add -A upstream || return 1
    if [ "${new}" = "${old}" ] && [ "${new_mf}" = "${old_mf}" ] && git "${cfg[@]}" diff --cached --quiet -- upstream; then
      echo "no package, manifest or upstream changes since the last commit; nothing to commit"
      return 2
    fi

    # Stage BEFORE testing. `git diff` ignores untracked files, so on the
    # first run -- when these files are not in the repo yet -- it reported
    # "unchanged" and skipped the commit, which is precisely the run that had
    # to make it. That is why site/changelog.json was never committed.
    git "${cfg[@]}" add src/data/changelog.json \
                        src/data/manifest.json || return 1
    git "${cfg[@]}" commit -q -m "site: package changelog for ${VERSION}" || return 1
    if [ "${STAGE_ONLY}" = yes ]; then
      # Its own branch, one per version, merged into ${BRANCH} on release.
      # Forced only so a retry of this same step can land; no other build
      # can ever push this name.
      git "${cfg[@]}" push -q -f origin "HEAD:refs/heads/release/${VERSION}"
    else
      git "${cfg[@]}" push -q origin "HEAD:${BRANCH}"
    fi
  }

  say "committing the build data and upstream files the site renders from"
  # A push can still lose a race with a commit that landed in the last second.
  # That is a retry, not a merge: resync and render again.
  local attempt rc
  for attempt in 1 2 3; do
    set +e; publish; rc=$?; set -e
    case "${rc}" in
      0) if [ "${STAGE_ONLY}" = yes ]; then
           echo "site commit staged on release/${VERSION} (attempt ${attempt})"
         else
           echo "site commit published (attempt ${attempt})"
         fi
         return 0 ;;
      2) return 0 ;;
    esac
    echo "could not publish (attempt ${attempt}); resyncing" >&2
    sleep $((attempt * 5))
  done
  die "gave up publishing the site commit after 3 attempts"
}

# Everything the site commit needs, asked BEFORE anything is published. These
# are all cheap and all fatal, and finding out about a detached HEAD after the
# SBOMs are already in R2 means a half-published build to clean up by hand.
site_preflight() {
  [ "${DRY_RUN}" = yes ] && return 0

  # The site commit is made in a clone of the site's repo under ${STAGE}, not
  # in this checkout, which it only reads (upstream/). So a dirty checkout is
  # no obstacle -- but what it publishes into upstream/ is whatever is on disk.
  BRANCH="${BRANCH:-main}"

  [ -z "${GIT_TOKEN_FILE}" ] || [ -r "${GIT_TOKEN_FILE}" ] \
    || die "cannot read ${GIT_TOKEN_FILE}"
  return 0
}

# Everything lives in functions, and the only top-level statement after them
# is this call. (publish_site once reset this checkout, rewriting this file
# underneath the running shell; bash parses a function whole. It works in its
# own clone of the site repo now, but the shape costs nothing to keep.)
main() {
  # ONE predicate for the preflight and the thing it preflights. Every check in
  # site_preflight exists for publish_site -- the dirty-worktree refusal, the
  # branch resolution, the token -- so two independent conditions would be two
  # places to drift, and the drift would show up as an hour-long build dying on
  # a check for work it was never going to do.
  local promote=yes
  [ "${NO_PROMOTE}" = no ] || promote=no

  [ "${promote}" = no ] || site_preflight
  generate_sboms
  attach_sboms
  build_changelog
  publish_r2
  if [ "${promote}" = no ]; then
    echo
    echo "--no-promote: no site commit, so nothing the page renders has moved"
    echo "described ${VERSION}; it is not the published build"
  else
    publish_site
    echo
    if [ "${STAGE_ONLY}" = yes ]; then
      echo "staged ${VERSION}: described, not yet the release"
    else
      echo "published ${VERSION}"
    fi
  fi
}

main
