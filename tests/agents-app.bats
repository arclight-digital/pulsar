#!/usr/bin/env bats
# The Agents app (rust/pulsar-agents) and what it shares with Settings
# (rust/pulsar-gui). What it decides (the session name and the command a new
# session starts with, the terminal's colors, how snapshots, diffs, meters
# and the Inbox read, the wheel, the sidebar's order) is the crates' tests,
# each under the name its case here had: rust/pulsar-agents/tests and
# rust/pulsar-gui/tests. Their GTK cases (the diff view and its comments,
# the shell panel, the terminal's menu, the launcher's lookup) are
# tests/gtk.rs there, which runs only under a display.
#
# Here: what the image ships for it, and the app run as a program. The
# program is PULSAR_AGENTS (the image's /usr/libexec/pulsar/pulsar-agents);
# its cases skip without it or without a display. scripts/root-check.sh runs
# this file against this commit's build under a private headless display.

setup() {
    REPO="${BATS_TEST_DIRNAME}/.."
    AGENTS="${PULSAR_AGENTS:-}"
    export HOME="${BATS_TEST_TMPDIR}/home"
    mkdir -p "$HOME"
    load app-session
}

# a case that fails before it ends the app leaves nothing running (the app
# holds no bats descriptor either: 3>&- where it starts)
teardown() { if [ -n "${APP_PID:-}" ]; then kill -TERM "$APP_PID" 2>/dev/null || true; fi; app_bus_end; }

fail() { echo "$*" >&2; return 1; }

need_app() {
    [ -n "${AGENTS}" ] || skip "no PULSAR_AGENTS (a build of rust/pulsar-agents)"
    [ -n "${WAYLAND_DISPLAY:-}${DISPLAY:-}" ] || skip "no display"
}

@test "the desktop entry starts the app from the image, under its own icon" {
    local d="${REPO}/system_files/usr/share/applications/digital.arclight.Pulsar.Agents.desktop"
    grep -qx 'Exec=/usr/libexec/pulsar/pulsar-agents' "$d"
    grep -qx 'Icon=digital.arclight.Pulsar.Agents' "$d"
    local i="${REPO}/system_files/usr/share/icons/hicolor"
    [ -f "${i}/scalable/apps/digital.arclight.Pulsar.Agents.svg" ]
    [ -f "${i}/symbolic/apps/digital.arclight.Pulsar.Agents-symbolic.svg" ]
    [ -f "${i}/16x16/apps/digital.arclight.Pulsar.Agents.svg" ]
    [ -f "${i}/32x32/apps/digital.arclight.Pulsar.Agents.svg" ]
    load image-steps
    image_installs_rust pulsar-agents
    if command -v desktop-file-validate >/dev/null; then desktop-file-validate "$d"; fi
}

@test "nothing in the app animates without end: an endless animation redraws the window every frame" {
    # the pulse on waiting and working sessions did, 240 frames a second on
    # a 240 Hz panel, and the app's memory grew with every frame (4.3 GB in
    # three days, 2026-11-26)
    run grep -rnw 'infinite' "${REPO}/rust/pulsar-agents/src" "${REPO}/rust/pulsar-gui/src"
    [ "$status" -eq 1 ] || fail "$output"
    run grep -rhc 'animation:' "${REPO}/rust/pulsar-agents/src/logic.rs"
    [ "$output" = 1 ] || fail "animations: $output (only the 900 ms settle after a move)"
}

@test "another machine's view: the wheel keys the app types are the CLI's, byte for byte" {
    # the CLI's (rust/pulsar-cli), bound there to tmux's user-keys
    local cli; cli=$(grep -rhE '^(pub )?const WHEEL_KEY_(UP|DOWN|CANCEL): &str = ' "${REPO}/rust/pulsar-cli/src")
    [ "$cli" = "$(printf '%s\n' 'const WHEEL_KEY_UP: &str = "\x1b[9001~";' \
        'const WHEEL_KEY_DOWN: &str = "\x1b[9002~";' 'const WHEEL_KEY_CANCEL: &str = "\x1b[9003~";')" ] || fail "$cli"
    # the app's (rust/pulsar-agents/src/logic.rs)
    local app; app=$(grep -E '^pub const WHEEL_KEY_(UP|DOWN|CANCEL): &\[u8\] = ' "${REPO}/rust/pulsar-agents/src/logic.rs")
    [ "$app" = "$(printf '%s\n' 'pub const WHEEL_KEY_UP: &[u8] = b"\x1b[9001~";' \
        'pub const WHEEL_KEY_DOWN: &[u8] = b"\x1b[9002~";' 'pub const WHEEL_KEY_CANCEL: &[u8] = b"\x1b[9003~";')" ] || fail "$app"
}

# ---------------------------------------------------------------------------
# the app, run as a program: under the display the test has, with a PATH of
# stand-ins (the CLI, tmux, git, timeout for its dconf read) and links to the
# few tools they use, never the image's
# ---------------------------------------------------------------------------
app_env() {
    app_bus || fail "no bus"
    app_env_vars
    STUB="${BATS_TEST_TMPDIR}/stub" LINKS="${BATS_TEST_TMPDIR}/links"
    mkdir -p "$STUB" "$LINKS" "${HOME}/p"
    local t
    for t in sh sleep; do ln -sf "$(command -v "$t")" "${LINKS}/$t"; done
    export CALLS="${BATS_TEST_TMPDIR}/calls"
    : > "$CALLS"
    cat > "${STUB}/pulsar" <<EOF
#!/bin/sh
echo "pulsar \$*" >> "${CALLS}"
case "\$*" in
"agent sessions --json") echo '[{"name": "work", "agent": "claude", "state": "waiting", "dir": "${HOME}/p", "started": 1764700000, "title": "Fix the login"}]' ;;
"agent attach work") echo "view: \${PULSAR_AGENT_VIEW:-} \${TERM_PROGRAM:-}" >> "${CALLS}"; exec sleep 60 ;;
"agent list --json"|"agent inbox --json"*|"machine list --json") echo '[]' ;;
esac
EOF
    printf '#!/bin/sh\necho "tmux $*" >> "%s"\n' "$CALLS" > "${STUB}/tmux"
    printf '#!/bin/sh\necho "git $*" >> "%s"\nexit 128\n' "$CALLS" > "${STUB}/git"
    printf '#!/bin/sh\necho "timeout $*" >> "%s"\nexit 1\n' "$CALLS" > "${STUB}/timeout"
    chmod +x "${STUB}"/*
}

app_run() {
    env -i HOME="$HOME" PATH="${STUB}:${LINKS}" PULSAR_CLI="${STUB}/pulsar" SHELL=/nonexistent \
        XDG_STATE_HOME="${HOME}/.local/state" XDG_DATA_HOME="${HOME}/.local/share" XDG_CACHE_HOME="${HOME}/.cache" \
        PULSAR_AGENT_TMUX_SOCKET=pulsar-agents-test "${APP_ENV[@]}" "$AGENTS" "$@"
}

@test "the app, run on a session: it lists the sessions through the CLI and attaches its own view of that one; TERM ends it" {
    need_app
    app_env
    app_run work 2> "${BATS_TEST_TMPDIR}/err" 3>&- &
    local pid=$!
    APP_PID=$pid
    for _ in $(seq 150); do grep -q '^view: ' "$CALLS" && break; sleep 0.1; done
    grep -qx 'pulsar agent sessions --json' "$CALLS" || fail "$(cat "$CALLS" "${BATS_TEST_TMPDIR}/err")"
    grep -qx 'pulsar agent attach work' "$CALLS" || fail "$(cat "$CALLS" "${BATS_TEST_TMPDIR}/err")"
    # through the app's own view of the session: no tmux keys or status line
    grep -qx 'view: 1 pulsar-agents' "$CALLS" || fail "$(cat "$CALLS")"
    # the session it is on is remembered
    for _ in $(seq 50); do grep -q '"last": "work"' "${HOME}/.local/state/pulsar/agents-app.json" 2>/dev/null && break; sleep 0.1; done
    grep -q '"last": "work"' "${HOME}/.local/state/pulsar/agents-app.json" || fail "$(cat "${HOME}/.local/state/pulsar/agents-app.json")"
    kill -TERM "$pid"
    local rc=0
    wait "$pid" || rc=$?
    [ "$rc" -eq 143 ] || fail "ended with $rc: $(cat "${BATS_TEST_TMPDIR}/err")"
    # and said nothing of a panic on its way
    ! grep -q 'panicked' "${BATS_TEST_TMPDIR}/err" || fail "$(cat "${BATS_TEST_TMPDIR}/err")"
}
