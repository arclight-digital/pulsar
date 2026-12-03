#!/usr/bin/env bats
# build.sh builds the Containerfile's base stage first and, on a pushed
# build, publishes it as <image>-base:<version>; the image is built on that
# local copy and records the pushed digest as digital.arclight.pulsar.base-image, which
# is what scripts/assemble builds a commit's half on. (The real path is the
# builder's: a manual run of the branch.)

setup() {
  # The scripts are entries that run this checkout's build of the Rust
  # programs (scripts/release-programs), named here by PULSAR_RUST_BIN.
  [ -x "${PULSAR_RUST_BIN:-}/pulsar-release" ] \
    || skip "needs the release programs: PULSAR_RUST_BIN=\$(scripts/release-programs)"
  for v in "${!PULSAR_@}"; do [ "${v}" = PULSAR_RUST_BIN ] || unset "${v}"; done
  BUILD="${BATS_TEST_DIRNAME}/../scripts/build.sh"
  BIN="${BATS_TEST_TMPDIR}/bin"
  LOG="${BATS_TEST_TMPDIR}/calls"
  mkdir -p "${BIN}"
  PATH="${BIN}:${PATH}"
  # podman: builds succeed and are logged; anything else ends the run here
  printf '#!/usr/bin/env bash\necho "podman $*" >> "%s"\n[ "$1" = build ] && exit 0\n[ "$1" = info ] && { echo "%s"; exit 0; }\nexit 1\n' "${LOG}" "${BATS_TEST_TMPDIR}" > "${BIN}/podman"
  # skopeo copy: logged, and writes the digest file it is asked for
  printf '#!/usr/bin/env bash\necho "skopeo $*" >> "%s"\nwhile [ $# -gt 0 ]; do [ "$1" = --digestfile ] && echo sha256:feed > "$2"; shift; done\nexit 0\n' "${LOG}" > "${BIN}/skopeo"
  for t in jq tar; do printf '#!/usr/bin/env bash\nexit 0\n' > "${BIN}/${t}"; done
  chmod +x "${BIN}"/*
}

@test "a pushed build: the base stage first, pushed, and the image built on it and naming its digest" {
  run "${BUILD}" --version 45.20261201.7 --image ghcr.io/example/pulsar --work "${BATS_TEST_TMPDIR}/work" --push --no-wallpapers
  calls=$(cat "${LOG}")
  base=$(grep -n -- '--target base' <<<"$calls" | cut -d: -f1 | head -1)
  push=$(grep -n 'skopeo copy .*containers-storage:localhost/pulsar-base-build:45.20261201.7 docker://ghcr.io/example/pulsar-base:45.20261201.7' <<<"$calls" | cut -d: -f1 | head -1)
  final=$(grep -n -- '--build-arg BASE=localhost/pulsar-base-build:45.20261201.7' <<<"$calls" | cut -d: -f1 | head -1)
  [ -n "$base" ] && [ -n "$push" ] && [ -n "$final" ] || { echo "$calls"; false; }
  [ "$base" -lt "$push" ] && [ "$push" -lt "$final" ] || { echo "$calls"; false; }
  # the base says what it is, and that it is not a system to install
  sed -n "${base}p" <<<"$calls" | grep -q 'org.opencontainers.image.description=Build input for Pulsar.*Not an operating system to install' || { echo "$calls"; false; }
  sed -n "${base}p" <<<"$calls" | grep -q 'org.opencontainers.image.source=https://github.com/arclight-digital/pulsar' || { echo "$calls"; false; }
  sed -n "${final}p" <<<"$calls" | grep -q -- '--label digital.arclight.pulsar.base-image=ghcr.io/example/pulsar-base@sha256:feed' || { echo "$calls"; false; }
  sed -n "${final}p" <<<"$calls" | grep -q -- '--pull=never' || { echo "$calls"; false; }
  # the image says what it is itself: labels carry through FROM, and the
  # base's description says "not an operating system to install"
  sed -n "${final}p" <<<"$calls" | grep -q 'org.opencontainers.image.description=Pulsar: stylish' || { echo "$calls"; false; }
  grep 'build-chunked-oci' <<<"$calls" | grep -q 'org.opencontainers.image.description=Pulsar: stylish' || { echo "$calls"; false; }
  # and the rechunk sets it again, with the other labels the image keeps
  grep 'build-chunked-oci' <<<"$calls" | grep -q -- '--label digital.arclight.pulsar.base-image=ghcr.io/example/pulsar-base@sha256:feed' || { echo "$calls"; false; }
}

@test "an unpushed build builds on its base and pushes and names nothing" {
  run "${BUILD}" --image localhost/pulsar --work "${BATS_TEST_TMPDIR}/work" --no-wallpapers
  calls=$(cat "${LOG}")
  grep -q -- '--target base' <<<"$calls" || { echo "$calls"; false; }
  grep -q -- '--build-arg BASE=localhost/pulsar-base-build:local' <<<"$calls" || { echo "$calls"; false; }
  ! grep -q 'pulsar-base:' <<<"$calls" || { echo "$calls"; false; }
  ! grep -q 'digital.arclight.pulsar.base-image' <<<"$calls" || { echo "$calls"; false; }
}
