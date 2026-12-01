#!/usr/bin/env bash
# Every cheap check in one place, run before anything expensive.
#
# This was .github/workflows/cli.yml until the repo left Actions. The checks
# are the same; what changed is when they run. There is no on-push CI any
# more, so the build host runs this at the top of every nightly and every
# weekly ISO build -- a syntax error that reaches main becomes a loudly
# failed build the same evening, not a latent surprise. Run it yourself
# before pushing; it is the same ~40 seconds it was on a runner.
#
# One honest regression from the Actions era: cli.yml ran on Ubuntu
# DELIBERATELY, because a jq object-value parse error once shipped to main
# when every local test ran on Fedora, whose jq was new enough to accept it.
# The build host is Fedora, so that older-toolchain canary is gone. If the
# CLI grows another dependency with version-sensitive syntax, test it against
# the oldest toolchain a user might run it on.
#
# Requires: shellcheck, bats, jq, xmllint (libxml2), python3.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${REPO}"

for tool in shellcheck bats jq xmllint python3; do
  command -v "${tool}" >/dev/null || { echo "missing: ${tool}" >&2; exit 2; }
done

say() { printf '\n==> %s\n' "$*"; }

# Every shell artifact in the repo, not just the CLI. The sbom/changelog
# scripts run both in the build and on user machines.
say "shellcheck"
shellcheck \
  scripts/akmods-cert.sh \
  scripts/alive-timeout.sh \
  scripts/build-installer-iso.sh \
  scripts/build-iso.sh \
  scripts/build.sh \
  scripts/builder-check.sh \
  scripts/hooks/pre-push \
  scripts/check-scx-btf.sh \
  scripts/check.sh \
  scripts/shellcheck-cli.sh \
  scripts/diff-chunk-metadata.sh \
  scripts/doc-portal-watch.sh \
  scripts/driver-check.sh \
  scripts/driver-check-inner.sh \
  scripts/flatpak-defaults.sh \
  scripts/gamemode-group.sh \
  scripts/gg \
  scripts/ggm \
  scripts/gl-nvidia.sh \
  scripts/lint-containerfile.sh \
  scripts/next-version.sh \
  scripts/nightly.sh \
  scripts/publish.sh \
  scripts/rechunk-selftest.sh \
  scripts/root-check.sh \
  scripts/rpm-sbom.sh \
  scripts/sbom-changelog.sh \
  scripts/repo-key.sh \
  scripts/shader-preview.sh \
  scripts/sign-file-oracle \
  scripts/steam-grants.sh \
  scripts/steam-gpu-watch.sh \
  scripts/sync-branding.sh \
  scripts/theme-test-image.sh \
  scripts/weekly.sh \
  tests/theme-gate/gate.sh \
  tests/theme-gate/run.sh \
  tests/theme-gate/session.sh \
  tests/theme-gate/bin/systemd-run
# Login shells source this one; its bash-only half runs only after its own
# BASH_VERSION check, so it is checked as bash.
shellcheck -s bash system_files/etc/profile.d/pulsar-agents.sh
# the CLI and its parts, as one program (see the script)
scripts/shellcheck-cli.sh
echo "shellcheck: clean"

# The signer holds the Secure Boot key, so a syntax error in it is a nightly
# that cannot sign. Compile-checking is the cheap half; the behaviour is
# covered by the shim's own end-to-end run.
say "compile-check the signer"
python3 -m py_compile scripts/pulsar-signer.py
echo "pulsar-signer: compiles"

# The theme engine runs at every first login, and a syntax error there is a
# desktop that stays stock forever (the unit fails, the stamp is never
# written, it fails again next login). pulsar-shortcuts runs at every login
# too; the screen reader and the command menu are a shortcut away. The rest
# are build and gate tooling.
say "compile-check the Python apps, the theme engine and its tooling"
for f in scripts/pulsar-theme scripts/pulsar-theme-picker scripts/pulsar-settings scripts/pulsar_theme_engine.py scripts/build-themes.py \
         scripts/pulsar-screen scripts/pulsar-menu scripts/pulsar-shortcuts scripts/pulsar_whats_new.py \
         scripts/render-theme-wallpapers.py tests/theme-gate/scenario.py \
         tests/theme-gate/fixtures/notes.py \
         scripts/pulsar-agent-gate scripts/pulsar-agents scripts/pulsar-esp-fallback scripts/pulsar-install-disk \
         scripts/pulsar-install-system scripts/pulsar-installer scripts/pulsar-mcp scripts/pulsar-presence \
         scripts/pulsar-welcome scripts/pulsar_gui.py scripts/pulsar_theme_cards.py scripts/pulsar-login-css cli/lib/safe_fs.py; do
  python3 - "$f" <<'PY'
import sys
compile(open(sys.argv[1]).read(), sys.argv[1], "exec")
PY
done
echo "python: compiles"

# The shell inside RUN instructions is shell too, and it is the most
# expensive place to have a syntax error: a quote left open by a missing
# line continuation costs a full image build to discover, which is exactly
# how it reached main once.
say "shellcheck the Containerfile RUN bodies"
./scripts/lint-containerfile.sh Containerfile Containerfile.nvidia Containerfile.installer

# The greenboot health checks are shipped shell too, and a syntax error in
# one of them is a red boot on every machine that pulls the image.
say "shellcheck the greenboot checks"
shellcheck system_files/usr/lib/greenboot/check/*/*.sh
echo "greenboot checks: clean"

# Under pipefail, `printf '%s\n' "$x" | grep -q` can answer "no" when the
# answer is yes: grep -q exits on its first match, bash's printf writes a line
# at a time, and a printf still writing dies of SIGPIPE, which pipefail
# reports. It takes printf being preempted mid-list, which is why it failed
# one nightly (2026-10-07) and not every one. Text already in a variable is
# searched with a here-string; this keeps it that way.
say "no printf or echo piped into grep -q"
if git grep -nE '^[^#]*(printf|echo)[^|]*\|[[:space:]]*grep[[:space:]]([^|]*[[:space:]])?-[a-zA-Z]*q' -- \
     cli scripts system_files; then
  echo "FAIL: search the text with a here-string instead: grep -q ... <<<\"\$x\"" >&2
  exit 1
fi
echo "printf into grep -q: none"

# A malformed XML file fails SILENTLY at the consumer. A stray double hyphen
# inside a comment in pulsar.xml made gnome-control-center drop the file
# whole, so the Appearance panel showed no Pulsar wallpapers while all eight
# PNGs sat correctly installed -- and nothing anywhere logged a reason. SVGs
# are XML too, and a broken mark is just a missing icon.
say "XML and SVG are well-formed"
n=0
while read -r f; do
  xmllint --noout "$f"
  n=$((n + 1))
done < <(find system_files system_files.nvidia system_files.installer assets \
           -type f \( -name '*.xml' -o -name '*.svg' -o -name '*.policy' \) 2>/dev/null)
echo "xmllint: ${n} file(s) well-formed"

say "bats"
# in parallel where GNU parallel is (one job per core): about 40 s, not 4 min
jobs=()
command -v parallel >/dev/null && jobs=(--jobs "$(nproc)")

# The suite never sees the caller's environment. On the build host this runs
# inside nightly.sh, which has by then exported IMAGE, the registry login
# (REGISTRY_AUTH_FILE) and build.env's PULSAR_*; at a desk none of them are
# set, and a desk's own HOME has a git credential helper in it. So a test could
# pass at every desk and fail every night: on 2026-10-12 next-version.sh took
# the night's IMAGE for its missing argument, and the preflight checked the
# real ghcr token through a test's stub curl. Tests clearing the names they
# knew about missed each new one. Here every pass gets the same few variables
# and a fresh home, wherever it runs.
homes=()
trap 'rm -rf "${homes[@]}"' EXIT
# On disk, in /var/tmp, never in /tmp: the builder's /tmp is tmpfs, 7.7 GB of
# its 16 GB of RAM, and the installer's disk tests alone write about 8 GB of
# images in parallel (with no loop devices, every block of each encrypted
# image is written). On 2026-10-12 the second pass filled it, GNU parallel
# could not write its buffers ("Is the disk full?"), and the run ended after
# 208 of 785 tests -- passing at every desk, whose /tmp is a disk.
# $@: what to run bats under (setpriv), if anything
suite() {
  local home
  home=$(mktemp -d -p /var/tmp)
  homes+=("$home")
  # run under setpriv, it is nobody's home
  [ "$#" -eq 0 ] || chown 65534:65534 "$home"
  "$@" env -i HOME="$home" TMPDIR="$home" PATH="$PATH" LANG="${LANG:-C.UTF-8}" \
      GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=safe.directory GIT_CONFIG_VALUE_0='*' \
    bats "${jobs[@]}" tests/
}
suite

# The build host runs this as root, and a test of a user session skips as
# root: agent add refuses root, and a refusal only a normal user meets can't
# be seen by one who isn't. That was 59 tests skipping every night, the
# whole agent sandbox among them, guarding nothing. So as root the suite
# runs again as nobody.
if [ "$(id -u)" -eq 0 ]; then
  say "bats, as a normal user"
  suite setpriv --reuid=65534 --regid=65534 --clear-groups
fi

# The installer's disk tests (Windows' partitions untouched, the root
# encrypted, a failed install taken back) skip where systemd-repart,
# cryptsetup and the mkfs tools are missing -- which a bare build host may
# be, every night, and a safety test that skips every night guards nothing.
# The driver check's tests skip without patch and cpio the same way. So where
# any is missing they run again here, in a Fedora container that has them;
# with neither the tools nor podman, this fails rather than pass on skips.
say "installer disk and driver check tests, with their tools"
disk_tools_missing=""
for t in systemd-repart cryptsetup sfdisk mkfs.btrfs mkfs.vfat mkfs.ext4 patch cpio; do
  command -v "$t" >/dev/null || disk_tools_missing+=" $t"
done
if [ -z "$disk_tools_missing" ]; then
  echo "this host has them: run above"
elif command -v podman >/dev/null; then
  echo "missing here:${disk_tools_missing}; running them in a container"
  # the image's own Fedora; and the checkout as it is, not relabelled (:Z gave
  # the whole working tree a private SELinux label)
  fedora=$(sed -n 's/^ARG FEDORA_VERSION=//p' Containerfile | head -n 1)
  disk_out=$(podman run --rm --security-opt label=disable -v "${REPO}:/opt/pulsar:ro" \
    "registry.fedoraproject.org/fedora:${fedora}" bash -c '
    dnf5 install -y -q bats python3 util-linux systemd-repart cryptsetup btrfs-progs dosfstools e2fsprogs patch cpio >/dev/null &&
    cd /opt/pulsar && TMPDIR=/var/tmp bats tests/install-disk.bats tests/esp-fallback.bats tests/driver-check.bats' 2>&1) \
    || { printf '%s\n' "$disk_out"; echo "FAIL: installer disk or driver check tests" >&2; exit 1; }
  printf '%s\n' "$disk_out"
  if grep -q "# skip needs" <<<"$disk_out"; then
    echo "FAIL: installer disk or driver check tests skipped even with the tools installed" >&2
    exit 1
  fi
else
  echo "FAIL: the installer disk and driver check tests need${disk_tools_missing}, or podman to run them in a container" >&2
  exit 1
fi

# The network speaker tests start a real PipeWire and WirePlumber, and skip
# where those are missing, as on the build host and in the dev toolbox. They
# always run here, in the image's own Fedora, so the WirePlumber running the
# hooks is the one that ships. The container has no sound card and no mDNS.
say "network speaker tests, with PipeWire and WirePlumber"
if command -v podman >/dev/null; then
  fedora=$(sed -n 's/^ARG FEDORA_VERSION=//p' Containerfile | head -n 1)
  audio_out=$(podman run --rm --security-opt label=disable -v "${REPO}:/opt/pulsar:ro" \
    "registry.fedoraproject.org/fedora:${fedora}" bash -c '
    dnf5 install -y -q bats python3 pipewire wireplumber pipewire-utils >/dev/null &&
    cd /opt/pulsar && TMPDIR=/var/tmp bats tests/network-sinks.bats' 2>&1) \
    || { printf '%s\n' "$audio_out"; echo "FAIL: network speaker tests" >&2; exit 1; }
  printf '%s\n' "$audio_out"
  if grep -q "# skip" <<<"$audio_out"; then
    echo "FAIL: network speaker tests skipped even with PipeWire installed" >&2
    exit 1
  fi
else
  echo "FAIL: the network speaker tests need podman to run them in a container" >&2
  exit 1
fi

# The tests that run glass.js and extension.js under node (through
# tests/fixtures/shell-js.mjs), and the polkit rule's, skip where node is
# missing: on the build host and in the gate's container, so until
# 2026-11-30 they ran in no check at all, and f91bd69e shipped one failing.
# They are tagged node, and always run here, in the image's own Fedora with
# its nodejs; a skip there fails.
say "glass, theme extension and polkit rule tests, with node"
if command -v podman >/dev/null; then
  fedora=$(sed -n 's/^ARG FEDORA_VERSION=//p' Containerfile | head -n 1)
  node_out=$(podman run --rm --security-opt label=disable -v "${REPO}:/opt/pulsar:ro" \
    "registry.fedoraproject.org/fedora:${fedora}" bash -c '
    dnf5 install -y -q bats nodejs jq git python3 >/dev/null &&
    cd /opt/pulsar && TMPDIR=/var/tmp bats --filter-tags node tests/' 2>&1) \
    || { printf '%s\n' "$node_out"; echo "FAIL: node tests" >&2; exit 1; }
  printf '%s\n' "$node_out"
  if grep -q "# skip" <<<"$node_out" || ! grep -qE '^1\.\.[1-9]' <<<"$node_out"; then
    echo "FAIL: node tests skipped, or none ran, even with node installed" >&2
    exit 1
  fi
else
  echo "FAIL: the node tests need podman to run them in a container" >&2
  exit 1
fi

# The CLI must behave on a machine that is not a Pulsar system: no bootc, no
# rpm-ostree, no sched_ext. Asserted rather than assumed, because "works on
# my laptop" is how the jq bug reached main.
say "degrade honestly on a non-Pulsar host"
./cli/pulsar --version
./cli/pulsar doctor --json | jq -e '.checks | length > 0' >/dev/null
./cli/pulsar doctor --json | jq -e 'all(.checks[]; .summary | length > 0)' >/dev/null
# report is what gets pasted from a machine that is misbehaving, so it has to
# assemble whatever sources are missing -- here, most of them.
./cli/pulsar report | jq -e '.report.schema == 1 and (.units | type == "object")' >/dev/null
echo "no manifest here, so this must fail cleanly rather than crash:"
# Pointed at a path that exists nowhere, because "here" is not always a
# non-Pulsar host: run on an actual Pulsar machine, the bare command finds
# the real /usr/share/pulsar/manifest.json and this check fails backwards.
if PULSAR_MANIFEST=/proc/no-such-manifest ./cli/pulsar manifest 2>/dev/null; then
  echo "pulsar manifest succeeded on a host with no manifest" >&2
  exit 1
fi
echo "ok"

say "all checks passed"
