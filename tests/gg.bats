#!/usr/bin/env bats
# Tests for gg and ggm, the Steam launch options, and for the part of
# `pulsar setup gamescale` that puts them in ~/.local/bin for launchers
# other than Steam, and for the image grant that makes Steam need none.
#
# gg and ggm are rust/gg, static binaries at /usr/bin/gg and ggm, run from
# PULSAR_GG and PULSAR_GGM (rust/target/x86_64-unknown-linux-gnu/release/gg
# and ggm once built, or the image's /usr/bin ones). Without them their
# cases skip: check.sh's container has no Rust binaries. The crate's own
# tests (rust/gg/tests) run in every build. The setup cases only copy gg and
# ggm around, so without the programs they copy stand-in files.
#
# Two things are pinned.
#
# 1. Flag forwarding. gg exists because `gamescale gamemoderun %command%`
#    hands a leading -x to gamemoderun, which tries to execute it and the game
#    never starts. So every case here asserts the exact argv gamescale
#    receives, one argument per line, so a split or merged argument shows.
#
# 2. The setup never clobbers. ~/.local/bin/gg may be someone's own script --
#    it was, on the machine these came from. A file that is not provably ours
#    must come out of setup byte-identical.

setup() {
    # GG_DIR: the gg and ggm this run tests, as the image's /usr/bin has them
    GG_DIR="${BATS_TEST_TMPDIR}/wrappers"
    mkdir -p "$GG_DIR"
    local w var
    for w in gg ggm; do
        var="PULSAR_${w^^}"
        if [ -n "${!var:-}" ]; then
            cp "${!var}" "${GG_DIR}/${w}"
        else
            printf '#!/bin/sh\n# a stand-in %s\nexit 99\n' "$w" > "${GG_DIR}/${w}"
        fi
        chmod 0755 "${GG_DIR}/${w}"
    done
    # PULSAR_CLI: the CLI, a build of rust/pulsar-cli; there is no other
    # (its bash went in 2026-12), so without one every case fails here
    [ -n "${PULSAR_CLI:-}" ] || { echo "gg.bats runs the CLI: PULSAR_CLI=<a build of rust/pulsar-cli> (scripts/release-programs builds one)" >&2; return 1; }
    PULSAR=$PULSAR_CLI
    unset PULSAR_CLI

    BIN="${BATS_TEST_TMPDIR}/bin"
    mkdir -p "$BIN"
    cp "${GG_DIR}/gg" "${GG_DIR}/ggm" "$BIN/"

    # gamescale records its argv, and whether it has an FD 9, and stops;
    # gamemoderun never runs, because gamescale is what would exec it.
    export ARGV_LOG="${BATS_TEST_TMPDIR}/argv" FD9_LOG="${BATS_TEST_TMPDIR}/fd9"
    cat > "${BIN}/gamescale" <<'EOF'
#!/bin/sh
printf '%s\n' "$@" > "$ARGV_LOG"
if [ -e /proc/self/fd/9 ]; then echo open > "$FD9_LOG"; fi
EOF
    chmod +x "${BIN}/gamescale"
    PATH="${BIN}:${PATH}"
}

# a case that runs gg or ggm needs the programs
wrappers() {
    if [ -z "${PULSAR_GG:-}" ] || [ -z "${PULSAR_GGM:-}" ]; then
        skip "needs the programs: PULSAR_GG and PULSAR_GGM=<the built gg and ggm>"
    fi
}

# The argv gamescale should have received, one argument per line.
expect_argv() {
    local want got
    want=$(printf '%s\n' "$@")
    got=$(cat "$ARGV_LOG")
    if [ "$got" != "$want" ]; then
        printf 'gamescale argv\n--- want\n%s\n--- got\n%s\n' "$want" "$got" >&2
        return 1
    fi
}

@test "gg: a bare %command% path goes to gamemoderun untouched" {
    wrappers
    run gg "/home/u/Steam Library/game.x86_64" --fullscreen
    [ "$status" -eq 0 ]
    expect_argv gamemoderun "/home/u/Steam Library/game.x86_64" --fullscreen
}

@test "gg: a real Steam %command% is not mistaken for flags" {
    wrappers
    run gg /home/u/.steam/steam/ubuntu12_32/steam-launch-wrapper -- \
        /home/u/.steam/steam/ubuntu12_32/reaper SteamLaunch AppId=1091500 -- \
        "/home/u/Proton - Experimental/proton" waitforexitandrun "/games/Cyberpunk 2077/bin/x64/Cyberpunk2077.exe" -skipStartScreen
    [ "$status" -eq 0 ]
    expect_argv gamemoderun /home/u/.steam/steam/ubuntu12_32/steam-launch-wrapper -- \
        /home/u/.steam/steam/ubuntu12_32/reaper SteamLaunch AppId=1091500 -- \
        "/home/u/Proton - Experimental/proton" waitforexitandrun "/games/Cyberpunk 2077/bin/x64/Cyberpunk2077.exe" -skipStartScreen
}

@test "gg: -x goes to gamescale, not gamemoderun" {
    wrappers
    run gg -x /games/game
    [ "$status" -eq 0 ]
    expect_argv -x gamemoderun /games/game
}

@test "gg: combined short flags go through as one" {
    wrappers
    run gg -wn /games/game
    [ "$status" -eq 0 ]
    expect_argv -wn gamemoderun /games/game
}

@test "gg: a combined flag ending in s or e takes the next word as its value; one with the value attached doesn't" {
    wrappers
    run gg -fs 1.5 /games/game
    [ "$status" -eq 0 ]
    expect_argv -fs 1.5 gamemoderun /games/game
    run gg -we FOO=1 /games/game
    expect_argv -we FOO=1 gamemoderun /games/game
    run gg -fs1.5 /games/game
    expect_argv -fs1.5 gamemoderun /games/game
    run gg -se1 /games/game
    expect_argv -se1 gamemoderun /games/game
}

@test "gg: -s takes its value with it" {
    wrappers
    run gg -s 1.0 /games/game
    [ "$status" -eq 0 ]
    expect_argv -s 1.0 gamemoderun /games/game
}

@test "gg: -e takes its value with it, = and all" {
    wrappers
    run gg -e PROTON_ENABLE_WAYLAND=1 /games/game
    [ "$status" -eq 0 ]
    expect_argv -e PROTON_ENABLE_WAYLAND=1 gamemoderun /games/game
}

@test "gg: the long forms take values too, mixed with bare flags" {
    wrappers
    run gg --scale 1.25 -x --env DXVK_HUD=fps /games/game
    [ "$status" -eq 0 ]
    expect_argv --scale 1.25 -x --env DXVK_HUD=fps gamemoderun /games/game
}

@test "gg: -- ends gamescale's flags and is not passed on" {
    wrappers
    run gg -x -- -game-that-starts-with-a-dash
    [ "$status" -eq 0 ]
    expect_argv -x gamemoderun -game-that-starts-with-a-dash
}

@test "gg: flags after the command belong to the game" {
    wrappers
    run gg /games/game -x -s 2
    [ "$status" -eq 0 ]
    expect_argv gamemoderun /games/game -x -s 2
}

@test "gg: a value flag with nothing after it ends the flags instead of hanging" {
    # `shift 2` with one argument left fails and shifts nothing, so without
    # the count check the parser spins on -s forever and nothing ever starts.
    wrappers
    run timeout 10 gg -s
    [ "$status" -eq 0 ]
    expect_argv gamemoderun -s
}

@test "ggm: is gg with the MangoHud flag" {
    wrappers
    run ggm /games/game
    [ "$status" -eq 0 ]
    expect_argv -m gamemoderun /games/game
}

@test "ggm: its own flags follow -m to gamescale" {
    wrappers
    run ggm -x -e K=V /games/game
    [ "$status" -eq 0 ]
    expect_argv -m -x -e K=V gamemoderun /games/game
}

@test "gg: FD 9, gamescale's restore lock, reaches gamescale through gg and ggm" {
    wrappers
    run gg /games/game 9>"${BATS_TEST_TMPDIR}/lock"
    [ "$status" -eq 0 ]
    [ "$(cat "$FD9_LOG")" = open ]
    rm "$FD9_LOG"
    run ggm /games/game 9>"${BATS_TEST_TMPDIR}/lock"
    [ "$status" -eq 0 ]
    [ "$(cat "$FD9_LOG")" = open ]
}

# Flatpak Steam and Faugus run gg inside their own runtime, whose glibc is
# older than the image's: a gg linked against the image's glibc would not
# start there. Runs ggm and gg in a throwaway container of Debian 11, glibc
# 2.31 (Steam Runtime 3's base; PULSAR_GG_OLD_IMAGE names another), with the
# stand-in gamescale. A dynamic build of rust/gg needs GLIBC_2.34 and stops
# there with "version `GLIBC_2.34' not found"; Fedora 40's 2.39 would not
# tell them apart. Needs podman and that image already pulled; not a "gg:"
# case, so the gate's run of this file, which has neither, leaves it out.
@test "static: gg and ggm start under an older glibc" {
    wrappers
    local image="${PULSAR_GG_OLD_IMAGE:-docker.io/library/debian:bullseye-slim}"
    command -v podman >/dev/null || skip "needs podman"
    podman image exists "$image" || skip "needs ${image} pulled"
    run podman run --rm --network none --ulimit core=0 --security-opt label=disable \
        -v "${BIN}:/t:ro" -e PATH=/t:/usr/bin -e ARGV_LOG=/dev/stdout -e FD9_LOG=/dev/null \
        "$image" /t/ggm -x /games/game
    [ "$status" -eq 0 ]
    [ "$output" = "$(printf '%s\n' -m -x gamemoderun /games/game)" ]
}

# ---------------------------------------------------------------------------
# pulsar setup gamescale: gg and ggm land beside gamescale in ~/.local/bin.
#
# Runs against a temporary HOME with a stub installer, and an `id` that says
# "not root", because the nightly runs this suite as root and the recipe
# refuses root.
# ---------------------------------------------------------------------------

setup_env() {
    export HOME="${BATS_TEST_TMPDIR}/home"
    mkdir -p "$HOME"
    unset XDG_STATE_HOME GAMESCALE_BINDIR
    export PULSAR_LAUNCH_WRAPPERS="${BATS_TEST_TMPDIR}/image"
    mkdir -p "$PULSAR_LAUNCH_WRAPPERS"
    cp "${GG_DIR}/gg" "${GG_DIR}/ggm" "$PULSAR_LAUNCH_WRAPPERS/"

    export INSTALLER_LOG="${BATS_TEST_TMPDIR}/installer"
    export PULSAR_GAMESCALE_INSTALLER="${BATS_TEST_TMPDIR}/install.sh"
    cat > "$PULSAR_GAMESCALE_INSTALLER" <<'EOF'
#!/bin/sh
printf '%s\n' "$*" >> "$INSTALLER_LOG"
exit "${INSTALLER_EXIT:-0}"
EOF
    chmod +x "$PULSAR_GAMESCALE_INSTALLER"

    cat > "${BIN}/id" <<'EOF'
#!/bin/sh
[ "$1" = "-u" ] && { echo 1000; exit 0; }
exec /usr/bin/id "$@"
EOF
    chmod +x "${BIN}/id"
    LB="${HOME}/.local/bin"
}

@test "setup gamescale: installs gg and ggm beside gamescale" {
    setup_env
    run "$PULSAR" setup gamescale --platform lutris
    [ "$status" -eq 0 ]
    [ "$(cat "$INSTALLER_LOG")" = "--platform lutris" ]
    cmp "${GG_DIR}/gg" "${LB}/gg"
    cmp "${GG_DIR}/ggm" "${LB}/ggm"
    [ -x "${LB}/gg" ] && [ -x "${LB}/ggm" ]
    [[ "$output" == *"gg %command%"* ]]
}

@test "setup gamescale: someone's own gg is left byte-identical" {
    setup_env
    mkdir -p "$LB"
    printf '#!/bin/sh\n# mine\nexec gamescale -x "$@"\n' > "${LB}/gg"
    chmod 0700 "${LB}/gg"
    cp "${LB}/gg" "${BATS_TEST_TMPDIR}/mine"
    run "$PULSAR" setup gamescale --platform lutris
    [ "$status" -eq 0 ]
    cmp "${BATS_TEST_TMPDIR}/mine" "${LB}/gg"
    [ "$(stat -c %a "${LB}/gg")" = 700 ]
    [[ "$output" == *"left ${LB}/gg alone"* ]]
    # and the one that was not taken still arrives
    cmp "${GG_DIR}/ggm" "${LB}/ggm"
}

@test "setup gamescale: a symlink named gg is the user's, and stays a symlink" {
    setup_env
    mkdir -p "$LB"
    cp "${GG_DIR}/gg" "${BATS_TEST_TMPDIR}/elsewhere"
    ln -s "${BATS_TEST_TMPDIR}/elsewhere" "${LB}/gg"
    run "$PULSAR" setup gamescale --platform lutris
    [ "$status" -eq 0 ]
    [ -L "${LB}/gg" ]
    [ "$(readlink "${LB}/gg")" = "${BATS_TEST_TMPDIR}/elsewhere" ]
}

@test "setup gamescale: an identical gg is fine, and rerunning changes nothing" {
    setup_env
    mkdir -p "$LB"
    cp "${GG_DIR}/gg" "${LB}/gg"
    run "$PULSAR" setup gamescale --platform lutris
    [ "$status" -eq 0 ]
    [[ "$output" == *"${LB}/gg is current"* ]]
    [[ "$output" != *"alone"* ]]
    run "$PULSAR" setup gamescale --platform lutris
    [ "$status" -eq 0 ]
    cmp "${GG_DIR}/gg" "${LB}/gg"
    cmp "${GG_DIR}/ggm" "${LB}/ggm"
}

@test "setup gamescale: the copy it installed is updated when the image's changes" {
    setup_env
    run "$PULSAR" setup gamescale --platform lutris
    [ "$status" -eq 0 ]
    printf '# fixed upstream\n' >> "${PULSAR_LAUNCH_WRAPPERS}/gg"
    run "$PULSAR" setup gamescale --platform lutris
    [ "$status" -eq 0 ]
    cmp "${PULSAR_LAUNCH_WRAPPERS}/gg" "${LB}/gg"
}

@test "setup gamescale: a copy edited after install is the user's now" {
    setup_env
    run "$PULSAR" setup gamescale --platform lutris
    [ "$status" -eq 0 ]
    printf '# my tweak\n' >> "${LB}/gg"
    cp "${LB}/gg" "${BATS_TEST_TMPDIR}/mine"
    printf '# fixed upstream\n' >> "${PULSAR_LAUNCH_WRAPPERS}/gg"
    run "$PULSAR" setup gamescale --platform lutris
    [ "$status" -eq 0 ]
    cmp "${BATS_TEST_TMPDIR}/mine" "${LB}/gg"
    [[ "$output" == *"left ${LB}/gg alone"* ]]
}

@test "setup gamescale: a failed install puts nothing in ~/.local/bin" {
    setup_env
    INSTALLER_EXIT=1 run "$PULSAR" setup gamescale --platform lutris
    [ "$status" -ne 0 ]
    [ ! -e "${LB}/gg" ]
    [ ! -e "${LB}/ggm" ]
}

@test "setup gamescale: --dry-run and --help write nothing" {
    setup_env
    run "$PULSAR" setup gamescale --dry-run --platform lutris
    [ "$status" -eq 0 ]
    [[ "$output" == *"would install ${LB}/gg"* ]]
    [ ! -e "${LB}/gg" ]
    run "$PULSAR" setup gamescale --help
    [ "$status" -eq 0 ]
    [ ! -e "${LB}/gg" ]
    [ ! -e "${HOME}/.local/state" ]
}

@test "setup gamescale: GAMESCALE_BINDIR moves gg with gamescale" {
    setup_env
    GAMESCALE_BINDIR="${HOME}/games/bin" run "$PULSAR" setup gamescale --platform lutris
    [ "$status" -eq 0 ]
    cmp "${GG_DIR}/gg" "${HOME}/games/bin/gg"
    [ ! -e "${LB}/gg" ]
}

@test "setup gamescale --uninstall: removes its own copies, never the user's" {
    setup_env
    run "$PULSAR" setup gamescale --platform lutris
    [ "$status" -eq 0 ]
    printf '#!/bin/sh\n# mine\n' > "${LB}/gg"
    run "$PULSAR" setup gamescale --uninstall
    [ "$status" -eq 0 ]
    [ ! -e "${LB}/ggm" ]
    [ "$(sed -n 2p "${LB}/gg")" = "# mine" ]
    [[ "$output" == *"left ${LB}/gg"* ]]
}

# ---------------------------------------------------------------------------
# Steam needs no setup: pulsar-steam-grants.service shows it the image's copies
# through host-os. What setup does for Steam is move an older home setup over.
# ---------------------------------------------------------------------------

steam_env() {
    setup_env
    export FLATPAK_LOG="${BATS_TEST_TMPDIR}/flatpak"
    cat > "${BIN}/flatpak" <<'EOF2'
#!/bin/sh
printf '%s\n' "$*" >> "$FLATPAK_LOG"
EOF2
    chmod +x "${BIN}/flatpak"
    export PULSAR_GAMESCALE_SYSTEM="${BATS_TEST_TMPDIR}/image/gamescale"
    printf '#!/bin/sh\n# the image gamescale\n' > "$PULSAR_GAMESCALE_SYSTEM"
    OV="${HOME}/.local/share/flatpak/overrides/com.valvesoftware.Steam"
    # no Steam running unless a test says so, whatever the host's is doing
    export XDG_RUNTIME_DIR="${BATS_TEST_TMPDIR}/run"
}

# The PATH the grant sets and the PATH setup migrates to must be one PATH.
# APP is steam or faugus. The grant's side is read from the program's source,
# rust/steam-grants (its crate tests pin the flatpak call that sets it): the
# format! string of <app>_path, its \-continued lines joined as Rust joins
# them, SANDBOX_BIN filled in.
image_path() {
    local src="${BATS_TEST_DIRNAME}/../rust/steam-grants/src/main.rs" bin
    bin=$(sed -n 's/^const SANDBOX_BIN: &str = "\(.*\)";$/\1/p' "$src")
    [ -n "$bin" ] || return 1
    awk -v app="$1" -v bin="$bin" '
        $0 ~ "let " app "_path = format!\\(" { on = 1 }
        on { text = text $0 "\n" }
        on && /\);/ { on = 0; done = 1 }
        END {
            if (!done) exit 1
            gsub(/\\\n[ \t]*/, "", text)
            if (!match(text, /"[^"]*"/)) exit 1
            v = substr(text, RSTART + 1, RLENGTH - 2)
            gsub(/\{SANDBOX_BIN\}/, bin, v)
            printf "%s", v
        }' "$src"
}

@test "steam-grants: the image ships gamescale's broker and starts its socket in every session" {
    # fetched from the tag, checked against a pinned hash, installed as user units
    local step="${BATS_TEST_DIRNAME}/../build/pulsar-build/src/steps/gamescale.rs"
    grep -qF '("tag", "systemd/gamescale-broker.socket",' "$step"
    grep -qF '("tag", "systemd/gamescale-broker@.service",' "$step"
    # the program the units run: the release's static binary, at /usr/bin
    grep -qF '("rel", "gamescale-x86_64",' "$step"
    grep -qF 'install(&format!("{SRC}/gamescale-x86_64"), "/usr/bin/gamescale", 0o755)' "$step"
    grep -qF 'for f in ["gamescale-broker.socket", "gamescale-broker@.service"]' "$step"
    grep -qF 'format!("/usr/lib/systemd/user/{f}")' "$step"
    load image-steps
    image_enables_global gamescale-broker.socket
    grep -qx 'enable gamescale-broker.socket' "${BATS_TEST_DIRNAME}/../system_files/usr/lib/systemd/user-preset/50-pulsar.preset"
}

@test "steam-grants: setup migrates to the same PATH the grant sets" {
    local steam faugus
    steam=$(image_path steam)
    faugus=$(image_path faugus)
    [[ "$steam" == /app/bin:*:/run/host/usr/lib/pulsar/sandbox-bin ]]
    [[ "$faugus" == /app/bin:*/OBSVkCapture/bin:/run/host/usr/lib/pulsar/sandbox-bin ]]
    # pulsar setup's (the Rust front's setup.rs)
    local setup="${BATS_TEST_DIRNAME}/../rust/pulsar-cli/src/setup.rs"
    grep -qxF "pub const STEAM_SANDBOX_PATH: &str = \"${steam}\";" "$setup"
    grep -qxF "pub const FAUGUS_SANDBOX_PATH: &str = \"${faugus}\";" "$setup"
}

@test "steam-grants: the unit runs the program the image installs, every boot" {
    local unit="${BATS_TEST_DIRNAME}/../system_files/usr/lib/systemd/system/pulsar-steam-grants.service"
    local cf="${BATS_TEST_DIRNAME}/../Containerfile"
    grep -qx 'ExecStart=/usr/libexec/pulsar/steam-grants' "$unit"
    if grep -q '^ConditionPathExists=!' "$unit"; then false; fi
    # the rust stage installs it, and userland takes the rust stage's /out
    grep -qE '^    for p in .*\bsteam-grants\b.*; do' "$cf"
    # shellcheck disable=SC2016 # the Containerfile's own ${p}, literally
    grep -qF 'install -D -m 0755 "target/release/${p}" "/out/usr/libexec/pulsar/${p}"' "$cf"
    grep -qx 'COPY --from=rust /out/ /' "$cf"
    grep -qx 'enable pulsar-steam-grants.service' "${BATS_TEST_DIRNAME}/../system_files/usr/lib/systemd/system-preset/50-pulsar.preset"
}

@test "setup gamescale: Steam alone installs nothing" {
    steam_env
    run "$PULSAR" setup gamescale
    [ "$status" -eq 0 ]
    [[ "$output" == *"nothing to install"* ]]
    [[ "$output" == *"gg %command%"* ]]
    [ ! -e "$INSTALLER_LOG" ]
    [ ! -e "${LB}/gg" ] && [ ! -e "${LB}/gamescale" ]
    [ ! -e "$FLATPAK_LOG" ]
    run "$PULSAR" setup gamescale --platform steam
    [ "$status" -eq 0 ]
    [ ! -e "$INSTALLER_LOG" ]
}

@test "setup gamescale: an old Steam setup moves to the image copies" {
    steam_env
    run "$PULSAR" setup gamescale --platform lutris
    [ "$status" -eq 0 ]
    cp "$PULSAR_GAMESCALE_SYSTEM" "${LB}/gamescale"
    mkdir -p "${OV%/*}"
    printf '[Environment]\nPATH=/app/bin:/app/utils/bin:/usr/bin:%s\n' "$LB" > "$OV"
    rm -f "$INSTALLER_LOG"
    run "$PULSAR" setup gamescale
    [ "$status" -eq 0 ]
    [ "$(cat "$FLATPAK_LOG")" = "override --user --env=PATH=$(image_path steam) com.valvesoftware.Steam" ]
    [ ! -e "${LB}/gg" ] && [ ! -e "${LB}/ggm" ] && [ ! -e "${LB}/gamescale" ]
    [ ! -e "$INSTALLER_LOG" ]
}

@test "setup gamescale: a running Steam keeps its old copies until it restarts" {
    steam_env
    run "$PULSAR" setup gamescale --platform lutris
    [ "$status" -eq 0 ]
    mkdir -p "${OV%/*}"
    printf '[Environment]\nPATH=/app/bin:/app/utils/bin:/usr/bin:%s\n' "$LB" > "$OV"
    # an instance directory for Steam, alive (this shell), and a stale one
    mkdir -p "${XDG_RUNTIME_DIR}/.flatpak/1" "${XDG_RUNTIME_DIR}/.flatpak/2"
    printf '[Application]\nname=com.valvesoftware.Steam\n' > "${XDG_RUNTIME_DIR}/.flatpak/1/info"
    echo $$ > "${XDG_RUNTIME_DIR}/.flatpak/1/pid"
    run "$PULSAR" setup gamescale
    [ "$status" -eq 0 ]
    [ "$(cat "$FLATPAK_LOG")" = "override --user --env=PATH=$(image_path steam) com.valvesoftware.Steam" ]
    [ -e "${LB}/gg" ] && [ -e "${LB}/ggm" ]
    [[ "$output" == *"Quit Steam (Steam menu > Exit) and open it again"* ]]
    # once Steam has exited (its pid gone), the same run removes them
    echo 999999999 > "${XDG_RUNTIME_DIR}/.flatpak/1/pid"
    run "$PULSAR" setup gamescale
    [ "$status" -eq 0 ]
    [ ! -e "${LB}/gg" ] && [ ! -e "${LB}/ggm" ]
}

@test "setup gamescale: takes the old installer's org.freedesktop.Flatpak grant out of Steam's and Faugus's user overrides" {
    steam_env
    FOV="${HOME}/.local/share/flatpak/overrides/io.github.Faugus.faugus-launcher"
    mkdir -p "${OV%/*}"
    printf '[Session Bus Policy]\norg.freedesktop.Flatpak=talk\n\n[Environment]\nPATH=%s\n' "$(image_path steam)" > "$OV"
    printf '[Session Bus Policy]\norg.freedesktop.Flatpak=talk\n\n[Environment]\nPATH=%s\n' "$(image_path faugus)" > "$FOV"
    run "$PULSAR" setup gamescale --platform steam faugus --dry-run
    [ "$status" -eq 0 ]
    [[ "$output" == *"would take the host-command grant (org.freedesktop.Flatpak) out of your Steam override"* ]]
    grep -qx 'org.freedesktop.Flatpak=talk' "$OV"
    run "$PULSAR" setup gamescale --platform steam faugus
    [ "$status" -eq 0 ]
    [[ "$output" == *"out of your Faugus override"* ]]
    [ "$(cat "$OV")" = "$(printf '[Session Bus Policy]\n\n[Environment]\nPATH=%s' "$(image_path steam)")" ]
    [ "$(cat "$FOV")" = "$(printf '[Session Bus Policy]\n\n[Environment]\nPATH=%s' "$(image_path faugus)")" ]
    [ ! -e "$FLATPAK_LOG" ]
}

@test "setup gamescale: Steam's migration leaves the user's own files" {
    steam_env
    mkdir -p "$LB"
    printf '#!/bin/sh\n# mine\n' > "${LB}/gg"
    printf '#!/bin/sh\n# an older gamescale\n' > "${LB}/gamescale"
    run "$PULSAR" setup gamescale
    [ "$status" -eq 0 ]
    [ "$(sed -n 2p "${LB}/gg")" = "# mine" ]
    [ "$(sed -n 2p "${LB}/gamescale")" = "# an older gamescale" ]
    [[ "$output" == *"left ${LB}/gamescale"* ]]
}

@test "setup gamescale: an override already on the image PATH is not rewritten" {
    steam_env
    mkdir -p "${OV%/*}"
    printf '[Environment]\nPATH=%s\n' "$(image_path steam)" > "$OV"
    run "$PULSAR" setup gamescale
    [ "$status" -eq 0 ]
    [ ! -e "$FLATPAK_LOG" ]
}

@test "setup gamescale: Steam with another launcher grants only the other, and keeps gg" {
    steam_env
    run "$PULSAR" setup gamescale --platform steam lutris
    [ "$status" -eq 0 ]
    [ "$(cat "$INSTALLER_LOG")" = "--platform lutris" ]
    cmp "${GG_DIR}/gg" "${LB}/gg"
}

@test "setup gamescale: --dry-run changes nothing for Steam" {
    steam_env
    run "$PULSAR" setup gamescale --platform lutris
    mkdir -p "${OV%/*}"
    printf '[Environment]\nPATH=/usr/bin:%s\n' "$LB" > "$OV"
    run "$PULSAR" setup gamescale --dry-run
    [ "$status" -eq 0 ]
    [[ "$output" == *"would point the PATH"* ]]
    [ -e "${LB}/gg" ]
    [ ! -e "$FLATPAK_LOG" ]
}

# ---------------------------------------------------------------------------
# Faugus is granted like Steam. Its games' launch arguments ran gamescale from
# ~/.local/bin until the copies there went, and then every launch hung.
# ---------------------------------------------------------------------------

@test "setup gamescale: Faugus installs nothing and moves to the image copies" {
    steam_env
    FOV="${HOME}/.local/share/flatpak/overrides/io.github.Faugus.faugus-launcher"
    mkdir -p "${FOV%/*}"
    printf '[Environment]\nPATH=/app/bin:/usr/bin:%s\n' "$LB" > "$FOV"
    run "$PULSAR" setup gamescale --platform faugus
    [ "$status" -eq 0 ]
    [ ! -e "$INSTALLER_LOG" ]
    [ ! -e "${LB}/gamescale" ]
    [ "$(cat "$FLATPAK_LOG")" = "override --user --env=PATH=$(image_path faugus) io.github.Faugus.faugus-launcher" ]
    [[ "$output" == *"Faugus launch arguments:  gg"* ]]
}

@test "setup gamescale: the copies stay while another app's override still runs them" {
    steam_env
    run "$PULSAR" setup gamescale --platform lutris
    [ "$status" -eq 0 ]
    cp "$PULSAR_GAMESCALE_SYSTEM" "${LB}/gamescale"
    mkdir -p "${OV%/*}"
    printf '[Environment]\nPATH=/usr/bin:%s\n' "$LB" > "$OV"
    FOV="${OV%/*}/io.github.Faugus.faugus-launcher"
    printf '[Environment]\nPATH=/app/bin:/usr/bin:%s\n' "$LB" > "$FOV"
    # Steam alone moves Steam, and leaves Faugus its copies
    run "$PULSAR" setup gamescale
    [ "$status" -eq 0 ]
    [ -e "${LB}/gg" ] && [ -e "${LB}/ggm" ] && [ -e "${LB}/gamescale" ]
    [[ "$output" == *"io.github.Faugus.faugus-launcher still runs them"* ]]
    # moving both lets them go
    run "$PULSAR" setup gamescale --platform steam faugus
    [ "$status" -eq 0 ]
    [ ! -e "${LB}/gg" ] && [ ! -e "${LB}/ggm" ] && [ ! -e "${LB}/gamescale" ]
}

@test "setup gamescale: a running Faugus keeps its old copies until it restarts" {
    steam_env
    run "$PULSAR" setup gamescale --platform lutris
    [ "$status" -eq 0 ]
    mkdir -p "${XDG_RUNTIME_DIR}/.flatpak/1"
    printf '[Application]\nname=io.github.Faugus.faugus-launcher\n' > "${XDG_RUNTIME_DIR}/.flatpak/1/info"
    echo $$ > "${XDG_RUNTIME_DIR}/.flatpak/1/pid"
    run "$PULSAR" setup gamescale --platform faugus
    [ "$status" -eq 0 ]
    [ -e "${LB}/gg" ] && [ -e "${LB}/ggm" ]
    [[ "$output" == *"Quit Faugus and any game it started and open it again"* ]]
}
