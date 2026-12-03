#!/usr/bin/env bats
# The version scheme, which is the one thing in this repo with an incident
# history: two builds computed the same tag on 2026-08-05 and again on
# 2026-08-07, and a hand-run build spent a number in the published series on
# 2026-08-08. next-version.sh's header is the argument; these are the assertions.
#
# The first behavioural tests of any build script here. They are cheap because
# the script's only external facts are `command -v oras`, `oras repo tags` and
# `date -u`, so a stub on PATH is the whole harness -- the idiom greenboot.bats
# already uses for loginctl.

# For `run --separate-stderr` below. Stating it turns "this bats is too old" from
# a warning printed beside passing tests into a refusal to run them.
bats_require_minimum_version 1.5.0

setup() {
  # These fixtures are a Fedora 44 version series (next-version's 45.* tag is
  # the other-release distractor), so the release is stated here, not
  # inherited: the scripts default it to the current release, and the build
  # host exports its own FEDORA_VERSION into every hand-run test.
  export FEDORA_VERSION=44
  # The builder exports PULSAR_* into /etc/pulsar/build.env, so a hand-run build
  # inherits them: PULSAR_CHANNEL=manual made the scheduled-channel tests below
  # assert scheduled output against the manual series, failing on the build host
  # and passing everywhere else. Clear the namespace -- the one test that wants a
  # channel sets it per-invocation.
  # The scripts are entries that run this checkout's build of the Rust
  # programs (scripts/release-programs), named here by PULSAR_RUST_BIN.
  [ -x "${PULSAR_RUST_BIN:-}/pulsar-release" ] \
    || skip "needs the release programs: PULSAR_RUST_BIN=\$(scripts/release-programs)"
  for v in "${!PULSAR_@}"; do [ "${v}" = PULSAR_RUST_BIN ] || unset "${v}"; done

  NV="${BATS_TEST_DIRNAME}/../scripts/next-version.sh"
  BIN="${BATS_TEST_TMPDIR}/bin"
  mkdir -p "${BIN}"
  PATH="${BIN}:${PATH}"
  DAY="$(date -u +%Y%m%d)"
}

# `oras repo tags <image>` prints one tag per line. $1 is that listing, $2 the
# exit status -- a failing lookup is a case with its own required behaviour.
stub_oras() {
  local listing="$1" status="${2:-0}"
  {
    echo '#!/usr/bin/env bash'
    echo 'if [ "$1" = "repo" ]; then'
    echo "cat <<'TAGS'"
    printf '%s\n' "${listing}"
    echo 'TAGS'
    echo "exit ${status}"
    echo 'fi'
    echo 'exit 0'
  } > "${BIN}/oras"
  chmod +x "${BIN}/oras"
}

# The version goes to stdout and the commentary to stderr, and that split is
# itself part of the contract -- nightly.sh captures stdout and would embed any
# stray narration into the tag. Tests that assert the version therefore run with
# the streams separated, so a new stderr line can never make one pass or fail.
nv() {
  run --separate-stderr "${NV}" "$@"
}

# Every expectation below is built from the day the test computed at setup. A
# run that straddles UTC midnight would compare against the wrong prefix.
same_day() {
  [ "${DAY}" = "$(date -u +%Y%m%d)" ] || skip "the run crossed UTC midnight"
}

# A registry holding the series, an old -dev tag from when the manual channel
# had its own, the floating tags, another day and another Fedora release --
# everything but the series that must NOT be counted.
mixed_tags() {
  printf '%s\n' latest 44 "44.${DAY}.0" "44.${DAY}.7" "44.${DAY}.9-dev" \
    44.20260101.9 "45.${DAY}.4"
}

@test "scheduled takes max+1 of the series" {
  stub_oras "$(mixed_tags)"
  nv ghcr.io/example/pulsar
  same_day
  [ "$status" -eq 0 ]
  [ "$output" = "44.${DAY}.8" ]
}

@test "manual draws from the same series: a manual build is a release candidate" {
  stub_oras "$(mixed_tags)"
  nv --channel manual ghcr.io/example/pulsar
  same_day
  [ "$status" -eq 0 ]
  [ "$output" = "44.${DAY}.8" ]
}

@test "REGRESSION: a manual build carries no -dev, so promoting it is a retag" {
  # Until 2026-10-01 manual builds were 44.<day>.N-dev, and a promoted one
  # still said -dev in About: the version is inside the image.
  stub_oras "$(printf '%s\n' latest "44.${DAY}.0")"
  nv --channel manual ghcr.io/example/pulsar
  same_day
  [[ "$output" =~ ^44\.[0-9]{8}\.[0-9]+$ ]]
  [ "$output" = "44.${DAY}.1" ]
}

@test "an old -dev tag does not raise the number" {
  stub_oras "$(printf '%s\n' "44.${DAY}.1" "44.${DAY}.9-dev")"
  nv ghcr.io/example/pulsar
  same_day
  [ "$output" = "44.${DAY}.2" ]
}

@test "a lookup that fails is fatal and prints no version" {
  # The invariant the header spends twenty lines on: the old .0 fallback here
  # is what let two runs claim one tag.
  stub_oras 'Error: unexpected status: 500 Internal Server Error' 1
  run "${NV}" ghcr.io/example/pulsar
  [ "$status" -eq 3 ]
  [[ "$output" == *"refusing to guess"* ]]
  [[ ! "$output" =~ ^44\. ]]
}

@test "a failed lookup shows what the registry said, for the person who has to fix it" {
  stub_oras 'Error: unexpected status: 500 Internal Server Error' 1
  nv ghcr.io/example/pulsar
  [ "$status" -eq 3 ]
  [ -z "$output" ]
  [[ "$stderr" == *"refusing to guess"* ]]
  [[ "$stderr" == *"Error: unexpected status: 500 Internal Server Error"* ]]
}

@test "no image is a usage error, and prints no version" {
  stub_oras "$(mixed_tags)"
  # Set the way nightly.sh sets it, which is where this ran on 2026-10-12 and
  # printed a version for an image nobody named.
  IMAGE=ghcr.io/example/pulsar nv
  [ "$status" -ne 0 ]
  [ -z "$output" ]
  [[ "$stderr" == *"usage: next-version.sh [--fedora N] [--channel scheduled|manual] <image>"* ]]
}

@test "with no oras it stops as a config error, not as a failed lookup" {
  local sandbox="${BATS_TEST_TMPDIR}/sandbox"
  mkdir -p "${sandbox}"
  ln -sf "$(command -v bash)" "${sandbox}/bash"
  run --separate-stderr env PATH="${sandbox}" "${NV}" ghcr.io/example/pulsar
  [ "$status" -eq 2 ]
  [ -z "$output" ]
  [ "$stderr" = "missing: oras" ]
}

@test "a repository that does not exist yet is the one narrow exception" {
  stub_oras 'Error: ghcr.io/example/pulsar: NAME_UNKNOWN: repository not found' 1
  nv ghcr.io/example/pulsar
  same_day
  [ "$status" -eq 0 ]
  # Announced rather than assumed: the version on stdout, the reason on stderr.
  [ "$output" = "44.${DAY}.0" ]
  [[ "$stderr" == *"first build"* ]]
}

@test "an unknown channel is a config error, not a default" {
  stub_oras "$(mixed_tags)"
  run "${NV}" --channel nightly ghcr.io/example/pulsar
  [ "$status" -eq 2 ]
  [[ "$output" == *"unknown channel"* ]]
}

@test "PULSAR_CHANNEL is honoured with no flag" {
  stub_oras "$(mixed_tags)"
  PULSAR_CHANNEL=manual nv ghcr.io/example/pulsar
  same_day
  [ "$status" -eq 0 ]
  [ "$output" = "44.${DAY}.8" ]
  [[ "$stderr" == *"channel manual"* ]]
}

@test "--fedora selects the release and its own series" {
  stub_oras "$(mixed_tags)"
  nv --fedora 45 ghcr.io/example/pulsar
  same_day
  [ "$output" = "45.${DAY}.5" ]
}

@test "--help prints the whole header, examples included" {
  # It used to print a line range that the header had outgrown, so the last
  # sentence and both examples were missing.
  run "${NV}" --help
  [ "$status" -eq 0 ]
  [[ "$output" == *"--channel manual"* ]]
  [[ "$output" == *"Fedora's own shape"* ]]
}
