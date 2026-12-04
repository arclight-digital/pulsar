#!/usr/bin/env bats
# The screen reader (pulsar-screen), what runs it (the command menu, its
# shortcut, `pulsar screen`), and the command menu (pulsar-menu).
# The portal's screenshot UI needs a desktop session; what is tested here is
# everything either side of it. tesseract and zbarimg are stubs: what they
# make of a real screenshot was checked by hand (see the commit), and is
# theirs to get right.
#
# The screen reader is rust/pulsar-screen, run from PULSAR_SCREEN
# (rust/target/release/pulsar-screen once built, or
# /usr/libexec/pulsar/pulsar-screen). Without it its cases skip: check.sh's
# container has no Rust binaries. The crate's own tests (rust/pulsar-screen/
# tests) run in every build and cover each of these cases under its name.
# The shortcuts the screen reader and the menu are offered on are
# rust/pulsar-shortcuts; its crate's tests run it on real gsettings and a
# private keyfile store.
#
# The menu is rust/pulsar-menu, run from PULSAR_MENU (the image's
# /usr/libexec/pulsar/pulsar-menu): its "menu:" cases run it as a program,
# under a display, and skip without both. What it lists, works out and runs
# is the crate's tests (rust/pulsar-menu/tests/menu.rs), each under the
# name its case here had.

setup() {
    REPO="${BATS_TEST_DIRNAME}/.."
    SCREEN="${PULSAR_SCREEN:-}"
    # PULSAR_CLI: the CLI, a build of rust/pulsar-cli; there is no other
    # (its bash went in 2026-12), so without one every case fails here
    [ -n "${PULSAR_CLI:-}" ] || { echo "desktop-commands.bats runs the CLI: PULSAR_CLI=<a build of rust/pulsar-cli> (scripts/release-programs builds one)" >&2; return 1; }
    PULSAR=$PULSAR_CLI
    unset PULSAR_CLI
    MENU="${PULSAR_MENU:-}"
    export HOME="${BATS_TEST_TMPDIR}/home"
    export XDG_CONFIG_HOME="$HOME/.config" XDG_STATE_HOME="$HOME/.local/state"
    mkdir -p "$HOME"
    STUB="${BATS_TEST_TMPDIR}/stub"
    mkdir -p "$STUB"
    export PATH="${STUB}:${PATH}"
    export NOTIFY_LOG="${BATS_TEST_TMPDIR}/notify.log" CLIP="${BATS_TEST_TMPDIR}/clip"
    : > "$NOTIFY_LOG"
    # one argument a line, a blank line after each call
    printf '#!/bin/sh\nfor a in "$@"; do printf "%%s\\n" "$a"; done >> "$NOTIFY_LOG"; echo >> "$NOTIFY_LOG"\n' > "${STUB}/notify-send"
    printf '#!/bin/sh\ncat > "$CLIP"\n' > "${STUB}/wl-copy"
    chmod +x "${STUB}/notify-send" "${STUB}/wl-copy"
    export PULSAR_SCREEN_IMAGE="${BATS_TEST_TMPDIR}/shot.png"
    : > "$PULSAR_SCREEN_IMAGE"
    load app-session
}

# a case that fails before the menu closes leaves nothing running (the menu
# holds no bats descriptor either: 3>&- where it starts)
teardown() { if [ -n "${APP_PID:-}" ]; then kill -TERM "$APP_PID" 2>/dev/null || true; fi; app_bus_end; }

fail() { echo "$*" >&2; return 1; }

# a screen case runs the built program, or skips
screen_tool() { [ -x "$SCREEN" ] || skip "needs the program: PULSAR_SCREEN=<the built pulsar-screen>"; }

# tesseract prints $OCR as it would: paragraphs, then a form feed
ocr() {
    export OCR="$1"
    printf '#!/bin/sh\n[ "$2" = - ] && [ "$4" = eng ] || { echo "bad args: $*" >&2; exit 1; }\nprintf "\\n%%s\\n\\n\\f" "$OCR"\n' > "${STUB}/tesseract"
    chmod +x "${STUB}/tesseract"
}

# qr CODE...: zbarimg finds these codes, or nothing (exit 4) with none or "".
# Its output as zbarimg 0.23 printed it on cherenkov 2026-11-09 for a picture
# of two codes (one a link) and one of a contact card: --raw, each code then a
# newline; --xml, a <symbol> each, its data in CDATA.
qr() {
    QR_DIR="${BATS_TEST_TMPDIR}/qr"
    rm -rf "$QR_DIR"; mkdir -p "$QR_DIR"
    local c n=0
    for c in "$@"; do
        [ -n "$c" ] || continue
        n=$((n + 1))
        printf '%s' "$c" > "${QR_DIR}/${n}"
    done
    export QR_DIR
    cat > "${STUB}/zbarimg" <<'SH'
#!/bin/bash
[ "$1" = --quiet ] || { echo "bad args: $*" >&2; exit 1; }
mode=$2
set -- "$QR_DIR"/*
[ -e "$1" ] || exit 4
case "$mode" in
    --raw) for f in "$@"; do cat "$f"; echo; done ;;
    --xml)
        printf "<barcodes xmlns='http://zbar.sourceforge.net/2008/barcode'>\n<source href='%s'>\n<index num='0'>\n" "$PULSAR_SCREEN_IMAGE"
        for f in "$@"; do
            printf "<symbol type='QR-Code' quality='1' orientation='UP'><polygon points='+25,+25 +25,+172 +174,+174 +172,+25'/><data><![CDATA[%s]]></data></symbol>\n" "$(cat "$f")"
        done
        printf '</index>\n</source>\n</barcodes>\n' ;;
esac
SH
    chmod +x "${STUB}/zbarimg"
}

@test "screen text: the text goes on the clipboard as read, and the notification says how much" {
    screen_tool
    ocr $'git push origin release/26.11.1\nfatal: the remote end hung up'
    run "$SCREEN" text
    [ "$status" -eq 0 ] || fail "$output"
    [ "$(cat "$CLIP")" = $'git push origin release/26.11.1\nfatal: the remote end hung up' ]
    grep -qx "Copied 2 lines of text" "$NOTIFY_LOG"
    grep -qx "git push origin release/26.11.1 fatal: the remote end hung up" "$NOTIFY_LOG"
    # a file it did not make is never deleted
    [ -e "$PULSAR_SCREEN_IMAGE" ]
}

@test "screen text: a long text is shortened in the notification, never on the clipboard" {
    screen_tool
    ocr "$(printf 'word %.0s' $(seq 1 60))"
    run "$SCREEN" text
    [ "$status" -eq 0 ]
    [ "$(wc -c < "$CLIP")" -eq 299 ]
    grep -qx "Copied 1 line of text" "$NOTIFY_LOG"
    [ "$(grep -x 'word word.*…' "$NOTIFY_LOG" | wc -m)" -eq 121 ]
}

@test "screen text: nothing read means nothing copied, and it says so" {
    screen_tool
    ocr ""
    run "$SCREEN" text
    [ "$status" -eq 0 ]
    [ ! -e "$CLIP" ]
    grep -qx "No text found" "$NOTIFY_LOG"
}

@test "screen qr: a link is copied and offered to open; plain text is just copied" {
    screen_tool
    qr "https://getpulsar.dev/blog"
    run "$SCREEN" qr
    [ "$status" -eq 0 ] || fail "$output"
    [ "$(cat "$CLIP")" = "https://getpulsar.dev/blog" ]
    grep -qx -- "--action=open=Open link" "$NOTIFY_LOG"
    grep -qx "Copied the QR code" "$NOTIFY_LOG"
    : > "$NOTIFY_LOG"
    qr "WIFI:S:home;T:WPA;P:hunter2;;"
    run "$SCREEN" qr
    [ "$(cat "$CLIP")" = "WIFI:S:home;T:WPA;P:hunter2;;" ]
    ! grep -q -- "--action" "$NOTIFY_LOG" || false
    : > "$NOTIFY_LOG"; rm -f "$CLIP"
    qr ""
    run "$SCREEN" qr
    [ "$status" -eq 0 ]
    [ ! -e "$CLIP" ]
    grep -qx "No QR code found" "$NOTIFY_LOG"
}

@test "REGRESSION: screen qr: two codes are both copied, and neither is offered to open" {
    screen_tool
    # --raw put them on two lines; the first one's "https:" made the whole
    # two-line text "a link", handed to xdg-open as one
    qr "https://evil.example/x" "https://getpulsar.dev/blog"
    run "$SCREEN" qr
    [ "$status" -eq 0 ] || fail "$output"
    [ "$(cat "$CLIP")" = $'https://evil.example/x\nhttps://getpulsar.dev/blog' ]
    run cat "$NOTIFY_LOG"
    [ "$output" = "$(printf '%s\n' --app-name=Pulsar --icon=edit-copy-symbolic -- "Copied 2 QR codes" \
        "https://evil.example/x https://getpulsar.dev/blog")" ]
}

@test "screen qr: a code of several lines is one code; a link with more after it is not offered" {
    screen_tool
    qr $'BEGIN:VCARD\nN:Doe;John\nTEL:+15551234\nEND:VCARD'
    run "$SCREEN" qr
    [ "$status" -eq 0 ] || fail "$output"
    [ "$(cat "$CLIP")" = $'BEGIN:VCARD\nN:Doe;John\nTEL:+15551234\nEND:VCARD' ]
    grep -qx "Copied the QR code" "$NOTIFY_LOG"
    : > "$NOTIFY_LOG"
    qr $'https://getpulsar.dev/\nrm -rf ~'
    run "$SCREEN" qr
    [ "$status" -eq 0 ] || fail "$output"
    grep -qx "Copied the QR code" "$NOTIFY_LOG"
    run grep -c -- "--action" "$NOTIFY_LOG"
    [ "$output" = 0 ]
}

@test "screen: a missing reader is said in words, and a bad call is a usage error" {
    screen_tool
    # a PATH with nothing on it but the stubs: no tesseract
    run env PATH="$STUB" "$SCREEN" text
    [ "$status" -eq 1 ]
    grep -qx "tesseract is not installed here." "$NOTIFY_LOG"
    run "$SCREEN" ocr
    [ "$status" -eq 2 ]
    [[ "$output" == *"usage: pulsar screen text | qr"* ]]
}

@test "the menu, the shortcut and pulsar screen run the screen reader the image installs" {
    local m="${REPO}/rust/pulsar-menu/src/lib.rs"
    grep -qF 'libexec: get("PULSAR_LIBEXEC").unwrap_or_else(|| "/usr/libexec/pulsar".into()),' "$m"
    grep -qF 's(&[&format!("{le}/pulsar-screen"), "text"]),' "$m"
    grep -qF 's(&[&format!("{le}/pulsar-screen"), "qr"]),' "$m"
    grep -qx 'pub const LIBEXEC: &str = "/usr/libexec/pulsar";' "${REPO}/rust/pulsar-shortcuts/src/lib.rs"
    grep -qF 'command: format!("{LIBEXEC}/pulsar-screen text"),' "${REPO}/rust/pulsar-shortcuts/src/lib.rs"
    grep -qF 'common::env_or("PULSAR_SCREEN_TOOL", "/usr/libexec/pulsar/pulsar-screen")' "${REPO}/rust/pulsar-cli/src/desktop.rs"
    load image-steps
    image_installs_rust pulsar-screen
    image_installs_rust pulsar-shortcuts
    image_installs_rust pulsar-menu
}

@test "the shortcuts are offered at every login by the program the image installs" {
    grep -qx 'ExecStart=/usr/libexec/pulsar/pulsar-shortcuts' \
        "${REPO}/system_files/usr/lib/systemd/user/pulsar-shortcuts.service"
    load image-steps
    image_enables_global pulsar-shortcuts.service
    image_installs_rust pulsar-shortcuts
}

@test "pulsar screen hands text|qr to the tool, and nothing else" {
    printf '#!/bin/sh\necho "tool $*"\n' > "${STUB}/tool"; chmod +x "${STUB}/tool"
    export PULSAR_SCREEN_TOOL="${STUB}/tool" PULSAR_MANIFEST="${BATS_TEST_TMPDIR}/m.json"
    echo '{}' > "$PULSAR_MANIFEST"
    run "$PULSAR" screen qr
    [ "$output" = "tool qr" ]
    run "$PULSAR" screen text extra
    [ "$status" -ne 0 ]
    run "$PULSAR" screen ocr
    [ "$status" -ne 0 ]
    [[ "$output" == *"usage: pulsar screen text | qr"* ]]
}

# ---------------------------------------------------------------------------
# pulsar-menu, run as a program: under the display the test has (root-check
# gives it a private headless one), with a PATH of stand-ins and links to the
# few tools they use, never the image's
# ---------------------------------------------------------------------------
need_menu() {
    [ -n "${MENU}" ] || skip "no PULSAR_MENU (a build of rust/pulsar-menu)"
    [ -n "${WAYLAND_DISPLAY:-}${DISPLAY:-}" ] || skip "no display"
}

# menu_env: the stand-in CLI, a PATH of stand-ins and links, and nothing of
# the caller's environment but the display, the bus and the home
menu_env() {
    app_bus || fail "no bus"
    app_env_vars
    LINKS="${BATS_TEST_TMPDIR}/links"
    mkdir -p "$LINKS"
    local t
    for t in sh cat sleep; do ln -sf "$(command -v "$t")" "${LINKS}/$t"; done
    export CALLS="${BATS_TEST_TMPDIR}/calls"
    : > "$CALLS"
    cat > "${STUB}/pulsar" <<EOF
#!/bin/sh
echo "pulsar \$*" >> "${CALLS}"
case "\$*" in
"agent sessions --json") echo '[{"name": "fix", "agent": "claude", "state": "waiting", "dir": "${HOME}/p"}]' ;;
"agent default") echo claude ;;
esac
EOF
    chmod +x "${STUB}/pulsar"
}

menu_run() {
    env -i HOME="$HOME" PATH="${STUB}:${LINKS}" PULSAR_CLI="${STUB}/pulsar" XDG_CACHE_HOME="${HOME}/.cache" \
        "${APP_ENV[@]}" "$MENU"
}

@test "menu: opened, it asks the CLI for the live sessions and the default agent; opened again, the open one closes, and both end with 0" {
    need_menu
    menu_env
    menu_run 2> "${BATS_TEST_TMPDIR}/first.err" 3>&- &
    local first=$!
    APP_PID=$first
    for _ in $(seq 100); do
        grep -qx 'pulsar agent sessions --json' "$CALLS" && grep -qx 'pulsar agent default' "$CALLS" && break
        sleep 0.1
    done
    grep -qx 'pulsar agent sessions --json' "$CALLS" || fail "$(cat "$CALLS" "${BATS_TEST_TMPDIR}/first.err")"
    grep -qx 'pulsar agent default' "$CALLS" || fail "$(cat "$CALLS")"
    # the shortcut pressed again: a second launch, which closes the open menu
    run menu_run
    [ "$status" -eq 0 ] || fail "second: $status $output"
    local rc=0
    for _ in $(seq 100); do kill -0 "$first" 2>/dev/null || break; sleep 0.1; done
    if kill -0 "$first" 2>/dev/null; then kill -TERM "$first"; fail "the open menu stayed open"; fi
    wait "$first" || rc=$?
    [ "$rc" -eq 0 ] || fail "first: $rc $(cat "${BATS_TEST_TMPDIR}/first.err")"
    # it ran nothing else: no session opened, no command started
    [ "$(sort -u "$CALLS")" = "$(printf '%s\n' 'pulsar agent default' 'pulsar agent sessions --json')" ] || fail "$(cat "$CALLS")"
}
