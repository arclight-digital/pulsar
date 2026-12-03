#!/usr/bin/env bash
# check.sh for one commit, in a container shaped like the nightly's builder,
# before that commit goes to main.
#
#   scripts/root-check.sh            check HEAD
#   scripts/root-check.sh <commit>   check that commit
#
# This is the gate scripts/hooks/pre-push reads. It used to be
# builder-check.sh, which boots a real builder for every check; each one bills
# a full hour of a dedicated 8-core instance however short the check, and in
# November that came to 116 builders and $27.66 (2026-11-26). So the check
# runs here, as close to the builder as a container gets:
#
#   - the commit itself, cloned into a fresh directory: never the working
#     tree, whose uncommitted changes the record would not describe
#   - root, on Fedora 44 with the tools the builder has
#   - 8 CPUs and 16 GB, like the builder's plan, so bats runs as many jobs as
#     it does there and runs out of memory where it would
#   - /tmp in RAM, 7.7 GB of it, like the builder's tmpfs (2026-10-12 filled
#     it, and nothing else showed that)
#   - the steps check.sh runs in containers of their own (the driver check's
#     tests, the network speaker tests, the node tests) run too, through this
#     machine's podman, so a pass covers them
#
# What it still is not: a VM with real loop devices and the night's exported
# environment (see builder-check.sh for the failures only the builder found).
# The nightly runs check.sh on a builder every night and still catches those.
#
# The container's image is built once and rebuilt when its Containerfile
# changes or it is a week old (for Fedora's updates). A pass is recorded as
# "<sha> passed <date> root-check" in the common git dir's local-checks.
#
# Exit 0 passed, 1 failed, 2 could not run the check at all.
set -euo pipefail
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# the infra checkout (signer-check's signd, boot-check's gate scripts): beside
# the main checkout, not this one; from a worktree (an agent session's
# .worktrees/<name>) ${REPO}/.. is .worktrees
INFRA="${PULSAR_INFRA:-$(dirname "$(git -C "${REPO}" rev-parse --path-format=absolute --git-common-dir)")/../infra}"
cd "${REPO}"
IMAGE=localhost/pulsar-root-check:44
CPUS=8 MEMORY=16g TMPFS=7700m

sha="$(git rev-parse --verify "${1:-HEAD}^{commit}")" || exit 2
record="$(git rev-parse --git-common-dir)/local-checks"
if [ -z "${1:-}" ] && ! git diff --quiet HEAD; then
  echo "note: uncommitted changes are not part of this check; it checks ${sha:0:12}" >&2
fi

ctx="${REPO}/tests/root-check"
want=$(sha256sum "${ctx}/Containerfile" | cut -c1-16)
have=$(podman image inspect --format '{{index .Labels "pulsar.containerfile"}}' "${IMAGE}" 2>/dev/null || true)
created=$(podman image inspect --format '{{.Created.Unix}}' "${IMAGE}" 2>/dev/null || echo 0)
if [ "${have}" != "${want}" ] || [ $(( $(date +%s) - created )) -gt $((7 * 86400)) ]; then
  echo "building ${IMAGE}"
  podman build -q --pull=newer --label "pulsar.containerfile=${want}" -t "${IMAGE}" "${ctx}" >/dev/null || exit 2
  podman image prune -f >/dev/null
fi

# On disk, never in /tmp (RAM). --no-hardlinks: the inner containers relabel
# this copy (:Z), and a hardlinked object is the same file as the repo's own.
work=$(mktemp -d -p /var/tmp pulsar-root-check.XXXXXX)
# check.sh runs the suite a second time as nobody, who has to read the copy
chmod 755 "${work}"
service=""
# shellcheck disable=SC2329 # run by the trap below
cleanup() {
  [ -z "${service}" ] || kill "${service}" 2>/dev/null || true
  rm -rf "${work}"
}
trap cleanup EXIT
git clone -q --no-hardlinks --no-checkout "${REPO}" "${work}/pulsar" || exit 2
git -C "${work}/pulsar" checkout -q --detach "${sha}" || exit 2

# check.sh's own containers start on this machine's podman, through a socket
# that lives as long as this check. The copy sits at the same path inside and
# out, so the -v paths check.sh hands podman name it on both sides.
podman system service --time=0 "unix://${work}/podman.sock" &
service=$!
for _ in $(seq 1 50); do [ -S "${work}/podman.sock" ] && break; sleep 0.1; done
[ -S "${work}/podman.sock" ] || { echo "podman's service did not start" >&2; exit 2; }

echo "checking ${sha:0:12} as root, ${CPUS} CPUs, ${MEMORY} memory, ${TMPFS} /tmp in RAM"
# Rootless podman gets no cpuset controller, so the CPU count is an affinity
# set inside (nproc follows it) plus a quota. Each limit is read back and the
# check refuses to run without it, rather than pass on the wrong shape.
set +e
podman run --rm --security-opt label=disable \
  --cpus "${CPUS}" --memory "${MEMORY}" --memory-swap "${MEMORY}" \
  --tmpfs "/tmp:size=${TMPFS}" \
  -v "${work}:${work}" -w "${work}/pulsar" \
  -e CONTAINER_HOST="unix://${work}/podman.sock" \
  -e CPUS="${CPUS}" \
  "${IMAGE}" bash -c '
    set -eu
    exec taskset -c "0-$((CPUS - 1))" bash -c "
      set -eu
      [ \"\$(nproc)\" -eq ${CPUS} ] || { echo \"shape: nproc is \$(nproc), not ${CPUS}\" >&2; exit 2; }
      [ \"\$(cat /sys/fs/cgroup/memory.max)\" != max ] || { echo \"shape: no memory limit\" >&2; exit 2; }
      [ \"\$(stat -f -c %T /tmp)\" = tmpfs ] || { echo \"shape: /tmp is not in RAM\" >&2; exit 2; }
      podman version --format \"{{.Server.Version}}\" >/dev/null || { echo \"shape: podman unreachable\" >&2; exit 2; }
      echo \"shape: nproc \$(nproc), memory.max \$(cat /sys/fs/cgroup/memory.max), /tmp \$(df -h --output=size /tmp | tail -n 1 | tr -d \" \"), podman reachable\"
      ./scripts/check.sh
    "'
rc=$?
set -e

# The build steps this commit changed, run for real. check.sh above never
# runs a RUN step; on 2026-12-01 a key check that passed every test here
# stopped the nightly, because the build's /root doesn't exist. Each step
# that changed since the build the published image came from (its revision
# label) runs in that image, pinned by digest, with this commit's files: its
# text, a file it mounts, an ARG it uses, or a file it reads
# (scripts/changed-steps). One container per Containerfile, the changed
# steps in file order (scripts/run-step), so a step sees what an earlier
# changed step made. No image is built. A changed step that needs a secret
# fails this check, except the NVIDIA signing step: scripts/signer-check runs
# it and phase 5 against a signer with a test key (halo's own signd).
# This commit's userland stage (its Rust programs among its files), built
# once into ${work}/userland for whatever below runs them.
userland_tree() {
  [ -d "${work}/userland" ] && return 0
  local tag="localhost/root-check-userland:$$" cid
  if ! podman build -q --target userland -t "${tag}" -f "${work}/pulsar/Containerfile" "${work}/pulsar" \
       > "${work}/userland-build.log" 2>&1; then
    tail -n 30 "${work}/userland-build.log" >&2
    echo "FAIL: this commit's userland stage did not build" >&2
    return 1
  fi
  cid=$(podman create "${tag}" true)
  mkdir -p "${work}/userland"
  podman cp "${cid}:/." "${work}/userland/"
  podman rm -f "${cid}" >/dev/null
  podman rmi -f "${tag}" >/dev/null
}

if [ "${rc}" -eq 0 ]; then
  echo "build steps this commit changed, run in the published image"
  set +e
  tools="${work}/pulsar/scripts"
  [ -x "${tools}/changed-steps" ] || tools="${REPO}/scripts"
  inspect=$(skopeo inspect --no-tags docker://ghcr.io/arclight-digital/pulsar:latest 2>&1) \
    || { echo "could not read the published image: ${inspect}" >&2; rc=2; }
  if [ "${rc}" -eq 0 ]; then
    base=$(jq -r '.Labels["org.opencontainers.image.revision"] // empty' <<<"${inspect}")
    git -C "${work}/pulsar" cat-file -e "${base}^{commit}" 2>/dev/null \
      || { echo "the published image's commit ${base:-?} is not in this repository; fetch it" >&2; rc=2; }
  fi
  if [ "${rc}" -eq 0 ]; then
    steps=$("${tools}/changed-steps" --repo "${work}/pulsar" --base "${base}") || rc=2
  fi
  secret_fail=0
  if [ "${rc}" -eq 0 ] && [ -n "${steps}" ]; then
    printf '%s\n' "${steps}" | sed 's/^/  /'
    for cf in Containerfile Containerfile.installer Containerfile.nvidia; do
      lines=$(awk -F'\t' -v f="${cf}" '$1 == f {print $2}' <<<"${steps}")
      [ -n "${lines}" ] || continue
      # A changed secret step can't run here, and the steps after it build on
      # what it made: that Containerfile waits for the builder. The others
      # still run, so everything else they would catch is reported now.
      secret=$(awk -F'\t' -v f="${cf}" '$1 == f && $3 ~ /^secret/ {print $2}' <<<"${steps}")
      if [ -n "${secret}" ] && [ "${cf}" = Containerfile.nvidia ] && [ -x "${tools}/signer-check" ] \
         && [ "$(wc -l <<<"${secret}")" = 1 ] \
         && sed -n "${secret}p" "${work}/pulsar/${cf}" | grep -q 'id=signer_token'; then
        # the signing step, with every changed step above it run first
        early=()
        while IFS= read -r l; do [ "${l}" -lt "${secret}" ] && early+=(--after "${l}"); done <<<"${lines}"
        echo "running ${cf}: the signing step (${secret}) and phase 5, against a test signer"
        if ! timeout 5400 "${tools}/signer-check" --repo "${work}/pulsar" --infra "${INFRA}" "${early[@]}" \
               > "${work}/signer-check.log" 2>&1; then
          tail -n 40 "${work}/signer-check.log" >&2
          echo "FAIL: ${cf}: the signing step did not pass against the test signer (above)" >&2
          rc=1
          break
        fi
        grep -E '^==> ' "${work}/signer-check.log" | sed 's/^/  /'
        lines=$(grep -vx "${secret}" <<<"${lines}")
        [ -n "${lines}" ] || { echo "  ${cf}: passed"; continue; }
      elif [ -n "${secret}" ]; then
        echo "FAIL: ${cf}: a changed step needs a secret, so ${cf} can only be checked on the builder; verify it there before it merges" >&2
        secret_fail=1
        continue
      fi
      case "${cf}" in
        Containerfile.nvidia) img=ghcr.io/arclight-digital/pulsar-nvidia ;;
        *) img=ghcr.io/arclight-digital/pulsar ;;
      esac
      digest=$(skopeo inspect --no-tags --format '{{.Digest}}' "docker://${img}:latest") \
        || { echo "could not read ${img}:latest's digest" >&2; rc=2; break; }
      last=$(tail -n 1 <<<"${lines}")
      after=()
      while IFS= read -r l; do [ "${l}" = "${last}" ] || after+=(--after "${l}"); done <<<"${lines}"
      # The nightly builds nvidia on the vanilla image it has just built from
      # this commit, so an nvidia step sees this commit's own files (the Rust
      # programs it runs among them), not the published image's: this commit's
      # userland stage, built once, copied over before the steps run. The
      # installer takes its backend (rust/pulsar-install-system and -disk)
      # from the image it is built FROM, so its steps get the same.
      extra=()
      if [ "${cf}" != Containerfile ] && grep -q '^FROM scratch AS userland' "${work}/pulsar/Containerfile"; then
        userland_tree || { rc=1; break; }
        extra=(--volume "${work}/userland:/run/pulsar-userland:ro" --prep "cp -a /run/pulsar-userland/. /")
        echo "  with this commit's userland over it, as the image it is built FROM"
      fi
      echo "running ${cf}: $(tr '\n' ' ' <<<"${lines}")in ${img}@${digest:0:19}"
      timeout 3600 "${tools}/run-step" --repo "${work}/pulsar" --image "${img}@${digest}" "${extra[@]}" \
        "${cf}" "${last}" "${after[@]}" > "${work}/steps-${cf}.log" 2>&1
      src=$?
      if [ "${src}" -ne 0 ]; then
        tail -n 30 "${work}/steps-${cf}.log" >&2
        echo "FAIL: ${cf}: a changed build step failed (above)" >&2
        rc=1
        break
      fi
      echo "  ${cf}: passed"
    done
  fi
  [ "${secret_fail}" = 0 ] || [ "${rc}" -ne 0 ] || rc=1

  # Tests of Rust programs that need what the crates' own tests stand in
  # for: the push gate with real git and a real socket, rpm-sbom with real
  # jq, the screen reader's commands, the installer's disk tool with real
  # systemd-repart, cryptsetup and mkfs on disk images, the theme engine on
  # the shipped themes and templates with GTK's own CSS parser, the
  # welcome's first-login stamp and its What's New, and the CLI's Rust
  # front beside the bash it hands to, with real tmux. In check.sh's
  # container, which has no Rust binaries, these cases skip or run the bash
  # alone. Here each file
  # runs against this commit's program, in the published image, as nobody,
  # with no network. Each line: the file, the variable that names the
  # program, where this commit's userland has it, how the result is judged,
  # and a bats -f filter (. for all). A file that runs several programs
  # names them all, the variables and the paths each joined by commas, in
  # the same order; each program goes in beside the others, so one that
  # runs another from its own folder finds this commit's.
  #
  #   alone  every case passes; a skip fails it like a failure.
  #   gtk    as alone, under the headless display the bash lines get: the
  #          file loads GTK (theme.bats parses gtk.css with it), or runs a
  #          program that does (the welcome, which must stamp and leave
  #          before GTK starts, and would crash there with no display).
  #   bash   the CLI's front (rust/pulsar-cli), which hands the commands it
  #          hasn't ported to the checkout's bash (the file's setup sets
  #          PULSAR_SH when the variable is set). The file runs twice, the
  #          bash alone (no variable) and through the front, and fails on
  #          any case whose result differs (ok, failed, skipped) and on a
  #          run cut short. A case of a command whose bash went when the
  #          front took it over skips in the bash run ("needs the front",
  #          the file's front_only), and the front's run must pass it or
  #          skip it for a reason of its own; its skip for want of the
  #          front, or a failure, fails the check, but for the published
  #          image's own failure in front_alone_fails below, which is
  #          listed. A case that fails in both is the published
  #          image's, not the front's, and is listed, not failed (on
  #          2026-12-03 six: doctor's warn-only gamemode, mangohud and
  #          flatpak-gl checks, Settings' Agents page, the Agents app's
  #          attach view, and the theme render's real-home check; the
  #          Settings case is a crate test now, and the render case runs
  #          on the fake dconf, whose real client wrote ~/.cache/dconf).
  real_tests='tests/agent-gate.bats PULSAR_AGENT_GATE usr/libexec/pulsar/pulsar-agent-gate alone .
tests/rpm-sbom.bats PULSAR_RPM_SBOM usr/libexec/pulsar/rpm-sbom alone .
tests/desktop-commands.bats PULSAR_SCREEN usr/libexec/pulsar/pulsar-screen alone ^(REGRESSION: )?screen[ :]
tests/install-disk.bats PULSAR_INSTALL_DISK usr/libexec/pulsar/pulsar-install-disk alone .
tests/theme.bats PULSAR_THEME usr/libexec/pulsar/pulsar-theme gtk .
tests/welcome.bats PULSAR_THEME,PULSAR_WELCOME,PULSAR_WHATS_NEW usr/libexec/pulsar/pulsar-theme,usr/libexec/pulsar/pulsar-welcome,usr/libexec/pulsar/pulsar_whats_new gtk .
tests/pulsar.bats PULSAR_CLI usr/bin/pulsar bash .
tests/theme.bats PULSAR_CLI usr/bin/pulsar bash .
tests/desktop-commands.bats PULSAR_CLI usr/bin/pulsar bash .'
  # The CLI's files load GTK here and there (Settings' Agents page, glass's
  # gtk.css parse), and GTK with no display crashes: on 2026-12-02 runs of
  # them in the published image left python segfaults in the host's crash
  # records. So a bash or gtk line's runs get a display: a private headless mutter
  # on buses of its own, in the container's own /tmp. Its socket is named by
  # its full path, which a test that moves XDG_RUNTIME_DIR doesn't lose.
  # shellcheck disable=SC2016 # expanded in the container
  real_headless='rt=/tmp/real-headless
mkdir -m 700 "${rt}" || exit 125
dbus-daemon --session --address="unix:path=${rt}/system_bus" --fork --nopidfile >/dev/null || exit 125
XDG_RUNTIME_DIR="${rt}" DBUS_SYSTEM_BUS_ADDRESS="unix:path=${rt}/system_bus" NO_AT_BRIDGE=1 \
  dbus-run-session -- mutter --headless --wayland --no-x11 --virtual-monitor 1280x800 > "${rt}/mutter.log" 2>&1 &
for _ in $(seq 100); do [ -S "${rt}/wayland-0" ] && break; sleep 0.1; done
[ -S "${rt}/wayland-0" ] || { echo "no headless display:"; cat "${rt}/mutter.log"; exit 125; }
WAYLAND_DISPLAY="${rt}/wayland-0" GDK_BACKEND=wayland GSK_RENDERER=cairo NO_AT_BRIDGE=1 "$@"'
  # bats' TAP as one line per case: "<number> <name><TAB>ok|fail|skip", or
  # front for a case skipped for want of the front (front_only)
  tap_cases() {
    awk '{ if (sub(/^not ok /, "")) s = "fail"; else if (sub(/^ok /, "")) s = "ok"; else next
           if (s == "ok" && match($0, / # skip( .*)?$/)) {
               s = (index(substr($0, RSTART), "needs the front") ? "front" : "skip")
               $0 = substr($0, 1, RSTART - 1)
           }
           print $0 "\t" s }'
  }
  if [ "${rc}" -eq 0 ] && grep -q '^FROM scratch AS userland' "${work}/pulsar/Containerfile"; then
    echo "tests that need this commit's Rust programs, in the published image"
    bats_dir="${HOME}/.cache/pulsar-bats/usr"
    if [ ! -x "${bats_dir}/bin/bats" ]; then
      echo "FAIL: no bats at ${bats_dir}/bin/bats" >&2
      rc=2
    elif ! digest_v=$(skopeo inspect --no-tags --format '{{.Digest}}' docker://ghcr.io/arclight-digital/pulsar:latest); then
      echo "FAIL: could not read the published image's digest" >&2
      rc=2
    elif ! userland_tree; then
      rc=1
    else
      while read -r tfile tvar tpath tmode tfilter; do
        [ -f "${work}/pulsar/${tfile}" ] || continue
        # each program: mounted at /usr/local/libexec/<name>, its variable set
        IFS=, read -r -a tvars <<<"${tvar}"
        IFS=, read -r -a tpaths <<<"${tpath}"
        if [ "${#tvars[@]}" != "${#tpaths[@]}" ]; then
          echo "FAIL: ${tfile}: ${#tvars[@]} variables for ${#tpaths[@]} programs" >&2
          rc=1
          break
        fi
        tmounts=() tenv=()
        for i in "${!tpaths[@]}"; do
          tbin="${work}/userland/${tpaths[i]}"
          if [ ! -x "${tbin}" ]; then
            echo "FAIL: ${tfile}: this commit's userland has no /${tpaths[i]}" >&2
            rc=1
            break 2
          fi
          tmounts+=(-v "${tbin}:/usr/local/libexec/${tpaths[i]##*/}:ro")
          tenv+=(-e "${tvars[i]}=/usr/local/libexec/${tpaths[i]##*/}")
        done
        # the first program: the bash lines' front, and the one named below
        tbin="${work}/userland/${tpaths[0]}"
        tprog=${tpaths[0]##*/}
        # /tmp of its own: the image's is 0755, and the push gate's socket
        # goes there. Started from a folder nobody owns: git refuses a
        # read-only checkout owned by another user ("dubious ownership"),
        # and the gate checks branch names with git in its working folder.
        # A gh case that fails can leave its fake GitHub running and the
        # run waiting, so each run has a limit, and running out fails it.
        # --init: timeout's TERM goes to podman, which passes it on to the
        # container's first process, and a bash or bats there as PID 1
        # ignores it, so the run went on to its end whatever the limit;
        # under an init it stops.
        # A UTF-8 locale, as a desktop session has: the screen reader's
        # notification is counted in characters. SHELL, as a session has:
        # tmux starts its panes with it, and nobody's own is nologin.
        # $@: the program's variable (-e), or nothing for the bash alone
        real_run() {
          local wrap=() tags=()
          [ "${tmode}" = alone ] || wrap=(bash -c "${real_headless}" real-headless)
          # node's cases (the Shell's JS) are check.sh's: its node container
          # runs them, and the image has no node, so here they would skip
          [ "${tmode}" = bash ] || tags=(--filter-tags '!node')
          timeout "${limit}" podman run --rm --init --network none --ulimit core=0 --security-opt label=disable \
            --tmpfs /tmp:mode=1777 --user 65534:65534 -e HOME=/tmp -e TMPDIR=/var/tmp -e LANG=C.UTF-8 \
            -e SHELL=/bin/bash -v "${work}/pulsar:/r:ro" -v "${bats_dir}:/b:ro" \
            "${tmounts[@]}" "$@" \
            -w /tmp "ghcr.io/arclight-digital/pulsar@${digest_v}" \
            "${wrap[@]}" /b/bin/bats "${tags[@]}" -f "${tfilter}" "/r/${tfile}" 2>&1 </dev/null
        }
        if [ "${tmode}" = alone ] || [ "${tmode}" = gtk ]; then
          limit=900
          t_out=$(real_run "${tenv[@]}")
          t_rc=$?
          planned=$(sed -n 's/^1\.\.//p' <<<"${t_out}" | head -n 1)
          passed=$(grep -c '^ok ' <<<"${t_out}" || true)
          if [ "${t_rc}" -ne 0 ] || grep -q '^ok .* # skip' <<<"${t_out}" \
             || [ -z "${planned}" ] || [ "${planned}" = 0 ] || [ "${passed}" != "${planned}" ]; then
            tail -n 30 <<<"${t_out}" >&2
            echo "FAIL: ${tfile} against this commit's ${tprog}${tpaths[1]:+ and the others} (rc ${t_rc}, ${passed}/${planned:-?} ok, skips fail)" >&2
            rc=1
            break
          fi
          echo "  ${tfile}: ${passed}/${planned} passed"
          continue
        fi
        # bash: the front, which must be the Rust build (a script there
        # would make both runs the bash, and the comparison pass on nothing)
        if [ "$(head -c 4 "${tbin}")" != $'\x7fELF' ]; then
          echo "FAIL: ${tfile}: this commit's /${tpath} is not the Rust front (no ELF header)" >&2
          rc=1
          break
        fi
        limit=1800
        crashed='[0-9]+ (Segmentation fault|Aborted|Bus error|Illegal instruction|Floating point exception)'
        b_out=$(real_run)
        b_rc=$?
        f_out=$(real_run -e "${tvar}=/usr/local/libexec/${tprog}")
        f_rc=$?
        b_cases=$(tap_cases <<<"${b_out}")
        f_cases=$(tap_cases <<<"${f_out}")
        why=""
        for run in bash front; do
          if [ "${run}" = bash ]; then out=${b_out} t_rc=${b_rc} cases=${b_cases}; else out=${f_out} t_rc=${f_rc} cases=${f_cases}; fi
          planned=$(sed -n 's/^1\.\.//p' <<<"${out}" | head -n 1)
          if [ "${t_rc}" -eq 124 ] || [ "${t_rc}" -eq 125 ] || [ -z "${planned}" ] || [ "${planned}" = 0 ] \
             || [ "$(grep -c . <<<"${cases}")" != "${planned}" ]; then
            why+="${why:+; }the ${run} run was cut short (rc ${t_rc}, $(grep -c . <<<"${cases}")/${planned:-?} cases)"
            tail -n 30 <<<"${out}" >&2
          fi
          # bash's word for a child a signal killed, where a failing case
          # shows it: a backstop, the display above is what keeps GTK whole
          if grep -qE "${crashed}" <<<"${out}"; then
            why+="${why:+; }something crashed in the ${run} run"
            grep -E "${crashed}" <<<"${out}" | head -n 10 >&2
          fi
        done
        # what the front's run must give: the bash's results; for a case only
        # the front runs, ok, or its own skip, or the failure of one the
        # published image fails whatever runs it (the Agents app's attach
        # view: tmux there asks the private bus for systemd)
        front_alone_fails='agent attach from the Agents app: a view of its own'
        want=$(awk -F'\t' -v allow="${front_alone_fails}" 'NR == FNR { f[$1] = $2; next }
                           $2 == "front" { r = f[$1]
                                           $2 = (r == "skip" || (r == "fail" && index($1, allow)) ? r : "ok") }
                           { print $1 "\t" $2 }' <(printf '%s\n' "${f_cases}") - <<<"${b_cases}")
        if [ "${want}" != "${f_cases}" ]; then
          why+="${why:+; }the front's results differ from the bash's"
          diff <(printf '%s\n' "${want}") <(printf '%s\n' "${f_cases}") | grep '^[<>]' \
            | sed 's/^</  bash: /; s/^>/  front:/' >&2
        fi
        if [ -n "${why}" ]; then
          echo "FAIL: ${tfile}, the bash and this commit's front: ${why}" >&2
          rc=1
          break
        fi
        # failed in both runs, or failed in the front's where the bash's had
        # no run of it: listed, with which
        alone=$(awk -F'\t' '$2 == "front" { print $1 }' <<<"${b_cases}")
        both=$(awk -F'\t' 'NR == FNR { a[$0] = 1; next } $2 == "fail" { print $1 (($1 in a) ? "  (run by the front alone: no bash run to compare)" : "") }' \
               <(printf '%s\n' "${alone}") - <<<"${f_cases}")
        echo "  ${tfile}: $(grep -c . <<<"${f_cases}") cases, the front's as the bash's:" \
          "$(grep -c $'\tok$' <<<"${f_cases}") ok, $(grep -c $'\tskip$' <<<"${f_cases}") skipped," \
          "$(grep -c . <<<"${alone}" || true) run by the front alone," \
          "$(grep -c . <<<"${both}" || true) failed (the published image's)"
        [ -z "${both}" ] || while IFS= read -r c; do echo "    ${c}"; done <<<"${both}"
      done <<<"${real_tests}"
    fi
  fi

  # L3: a commit that changes how the machine boots is booted. The image is
  # assembled the nightly's way on the published base (scripts/assemble:
  # the changed base steps, then everything below the Containerfile's base
  # marker, verbatim) and booted in a VM here through the nightly's own boot
  # gate (scripts/boot-check). A few minutes, and only for these paths: the
  # boot-time files, the build program whose steps now hold the unit enables,
  # presets and initramfs (build/pulsar-build), and the helpers units run at
  # boot.
  if [ "${rc}" -eq 0 ] && [ -x "${tools}/assemble" ]; then
    boot_paths=$(git -C "${work}/pulsar" diff --name-only "${base}" HEAD -- \
      Containerfile 'system_files/etc' 'system_files/usr/lib/systemd' 'system_files/usr/lib/greenboot' \
      'system_files/usr/lib/udev' 'system_files/usr/lib/tmpfiles.d' 'system_files/usr/lib/sysctl.d' \
      'system_files/usr/lib/modules-load.d' 'system_files/usr/lib/dracut' 'system_files/usr/lib/bootc' \
      'system_files/usr/lib/modprobe.d' 'system_files/usr/lib/kernel' tests/boot-probes \
      scripts/boot-check scripts/assemble \
      build/pulsar-build rust/gamemode-group rust/steam-grants rust/flatpak-defaults \
      rust/pulsar-esp-fallback 2>/dev/null)
    if [ -n "${boot_paths}" ]; then
      echo "boot-time files changed; assembling on the published base and booting it:"
      head -n 12 <<<"${boot_paths}" | while IFS= read -r p; do echo "  ${p}"; done
      timeout 5400 "${tools}/assemble" --repo "${work}/pulsar" --infra "${INFRA}" > "${work}/assemble.log" 2>&1
      arc=$?
      grep -E '^(==> |PASS |FAIL )' "${work}/assemble.log" | sed 's/^/  /'
      if [ "${arc}" -ne 0 ]; then
        tail -n 40 "${work}/assemble.log" >&2
        echo "FAIL: the assembled image did not build or did not boot clean (above)" >&2
        rc=1
      else
        echo "  booted: every boot check and probe passed"
      fi
    fi
  fi
  set -e
fi

if [ "${rc}" -eq 0 ]; then
  # What the nightly must reproduce: the fingerprint of Pulsar's own files,
  # as a note on the commit (refs/notes/pulsar-userland, pushed with main).
  # nightly.sh builds nothing whose userland differs (scripts/userland-fingerprint).
  if grep -q '^FROM scratch AS userland' "${work}/pulsar/Containerfile"; then
    fpt="${work}/pulsar/scripts/userland-fingerprint"
    [ -x "${fpt}" ] || fpt="${REPO}/scripts/userland-fingerprint"
    fp=$("${fpt}" --repo "${work}/pulsar") || { echo "root check: could not fingerprint the userland" >&2; exit 2; }
    git notes --ref=pulsar-userland add -f -m "${fp}" "${sha}"
    echo "userland ${fp:0:16} recorded on ${sha:0:12}: push refs/notes/pulsar-userland with main"
  fi
  printf '%s passed %s root-check\n' "${sha}" "$(date -u -Iseconds)" >> "${record}"
  echo "root check: ${sha:0:12} PASSED"
  exit 0
fi
[ "${rc}" -eq 2 ] && { echo "root check: ${sha:0:12} could not run" >&2; exit 2; }
echo "root check: ${sha:0:12} FAILED" >&2
exit 1
