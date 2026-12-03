#!/usr/bin/env bats
# `pulsar theme` and the theme engine it hands to.
#
# The verb is a doorway: it must pass arguments through untouched (including
# --json and --help, which the CLI's own flag parsing would otherwise eat)
# and say plainly when the engine is not there. The engine tests stay on the
# commands that need no session bus -- list, audit, render, config -- so they
# run on a build host; what needs a live GNOME session is what
# tests/theme-gate/ is for.

setup() {
    REPO="${BATS_TEST_DIRNAME}/.."
    # PULSAR_CLI: another build of the CLI (the Rust front, handing the rest
    # to this checkout's bash); see tests/pulsar.bats
    PULSAR="${PULSAR_CLI:-${REPO}/cli/pulsar}"
    if [ -n "${PULSAR_CLI:-}" ]; then export PULSAR_SH="${REPO}/cli/pulsar"; fi
    unset PULSAR_CLI
    ENGINE="${PULSAR_THEME:-${REPO}/scripts/pulsar-theme}"
    STUB="${BATS_TEST_TMPDIR}/engine"
    printf '#!/bin/sh\nprintf "%%s|" "$@"\n' > "$STUB"
    chmod +x "$STUB"
    export HOME="${BATS_TEST_TMPDIR}/home"
    export XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share" XDG_STATE_HOME="$HOME/.local/state"
    # the checkout's themes and templates, even on a Pulsar host that has
    # its own installed under /usr/share
    export PULSAR_THEME_PATH="${REPO}/system_files/usr/share/pulsar/themes"
    export PULSAR_THEME_TEMPLATES="${REPO}/system_files/usr/share/pulsar/theme/templates"
    mkdir -p "$HOME"
}

@test "theme with no command prints its usage" {
    PULSAR_THEME_ENGINE=/nonexistent run "$PULSAR" theme
    [ "$status" -eq 0 ]
    [[ "$output" == *"usage: pulsar theme"* ]]
    [[ "$output" == *"revert"* ]]
}

@test "theme passes arguments through untouched, --json included" {
    PULSAR_THEME_ENGINE="$STUB" run "$PULSAR" theme restart-apps --json
    [ "$status" -eq 0 ]
    [ "$output" = "restart-apps|--json|" ]
}

@test "theme set passes the theme and flags through" {
    PULSAR_THEME_ENGINE="$STUB" run "$PULSAR" theme set gruvbox --variant light --no-restart
    [ "$status" -eq 0 ]
    [ "$output" = "set|gruvbox|--variant|light|--no-restart|" ]
}

@test "theme --help is the verb's usage, not the top-level one" {
    PULSAR_THEME_ENGINE="$STUB" run "$PULSAR" theme --help
    [ "$status" -eq 0 ]
    [[ "$output" == *"usage: pulsar theme"* ]]
}

@test "theme fails cleanly when the engine is missing" {
    PULSAR_THEME_ENGINE=/nonexistent/pulsar-theme run "$PULSAR" theme list
    [ "$status" -ne 0 ]
    [[ "$output" == *"theme engine not found"* ]]
}

@test "top-level usage mentions the theme verb" {
    run "$PULSAR" --help
    [[ "$output" == *"pulsar theme <command>"* ]]
}

@test "engine lists every shipped theme, brand first and dark-leading, none broken" {
    run python3 "$ENGINE" list
    [ "$status" -eq 0 ]
    [ "$(printf '%s\n' "$output" | wc -l)" -ge 20 ]
    [ -z "$(printf '%s\n' "$output" | grep '^!')" ]
    # every theme follows Dark Style except the one-sided ones: Dracula,
    # Alucard, Poimandres and Synthwave '84 as upstream ships them, the
    # two CRT phosphors, and Magnetosphere and Eclipse (no aurora or
    # eclipse by day)
    [ "$(printf '%s\n' "$output" | grep -vc '\[dark+light\]')" -eq 8 ]
    printf '%s\n' "$output" | grep -q '^  magnetosphere .*\[dark\]$'
    printf '%s\n' "$output" | grep -q '^  eclipse .*\[dark\]$'
    printf '%s\n' "$output" | grep -q '^  phosphor .*\[dark\]$'
    printf '%s\n' "$output" | grep -q '^  amber .*\[dark\]$'
    printf '%s\n' "$output" | grep -q '^  dracula .*\[dark\]$'
    printf '%s\n' "$output" | grep -q '^  poimandres .*\[dark\]$'
    printf '%s\n' "$output" | grep -q '^  synthwave-84 .*\[dark\]$'
    printf '%s\n' "$output" | grep -q '^  alucard .*\[light\]$'
    [ "$(printf '%s\n' "$output" | head -1 | awk '{print $1}')" = pulsar ]
    [ "$(printf '%s\n' "$output" | tail -1 | awk '{print $1}')" = alucard ]
}

@test "every shipped theme passes the WCAG AA audit" {
    run python3 "$ENGINE" audit
    [ "$status" -eq 0 ]
    ! [[ "$output" == *FAIL* ]]
}

@test "render writes every target and leaves the real home alone" {
    out="${BATS_TEST_TMPDIR}/render"
    run python3 "$ENGINE" render pulsar "$out"
    [ "$status" -eq 0 ]
    grep -q -- '--accent-bg-color: #3ecbff' "$out/.config/gtk-4.0/gtk.css"
    grep -q 'prefers-color-scheme: light' "$out/.config/gtk-4.0/gtk.css"
    grep -q '^\[Dark\]' "$out/.local/share/org.gnome.Ptyxis/palettes/pulsar-pulsar.palette"
    [ -s "$out/.local/share/gtksourceview-5/styles/pulsar-pulsar-dark.xml" ]
    [ -s "$out/.local/state/pulsar-theme/shell/gnome-shell-dark.css" ]
    [ -s "$out/.local/state/pulsar-theme/shell/gnome-shell-light.css" ]
    [ ! -e "$HOME/.config/gtk-4.0" ]
}

@test "rendered GtkSourceView schemes are well-formed XML" {
    out="${BATS_TEST_TMPDIR}/render"
    for t in pulsar gruvbox dracula; do
        python3 "$ENGINE" render "$t" "$out" >/dev/null
    done
    for f in "$out"/.local/share/gtksourceview-5/styles/*.xml; do
        python3 -c 'import sys, xml.etree.ElementTree as E; E.parse(sys.argv[1])' "$f"
    done
}

@test "an unknown theme is an error, not a guess" {
    run python3 "$ENGINE" render no-such-theme "${BATS_TEST_TMPDIR}/x"
    [ "$status" -ne 0 ]
    [[ "$output" == *"no theme 'no-such-theme'"* ]]
}

@test "restart-prompt defaults on and remembers off" {
    run python3 "$ENGINE" config
    [[ "$output" == *"restart-prompt = on"* ]]
    python3 "$ENGINE" config restart-prompt off >/dev/null
    run python3 "$ENGINE" config restart-prompt
    [[ "$output" == *"restart-prompt = off"* ]]
    grep -qx 'restart-prompt = off' "$XDG_CONFIG_HOME/pulsar/theme.conf"
}

@test "the user preset lists the theme units the Containerfile enables" {
    preset="${REPO}/system_files/usr/lib/systemd/user-preset/50-pulsar.preset"
    load image-steps
    for u in init notice guard; do
        grep -qx "enable pulsar-theme-$u.service" "$preset"
        image_enables_global "pulsar-theme-$u.service"
    done
    # the guard runs the engine's login check, after the Shell is up
    unit="${REPO}/system_files/usr/lib/systemd/user/pulsar-theme-guard.service"
    grep -qx 'ExecStart=/usr/libexec/pulsar/pulsar-theme window-glass --login' "$unit"
    grep -qx 'WantedBy=graphical-session.target' "$unit"
    grep -q '^After=.*graphical-session.target' "$unit"
}

# The Shell failed to load the extension: nothing draws the glass behind
# GTK's clear windows, so gtk.css goes solid until it loads again. The fake
# is the Shell's GetExtensionInfo reply (ExtensionState 3 error, 4 out of
# date, 1 active, 6 initialized), in GNOME 51's own form:
# reply STATE [ENABLED] [ERROR].
glass_env() {
    fake_dconf
    setkey /org/gnome/shell/extensions/pulsar-theme/glass true
    setkey /org/gnome/shell/extensions/pulsar-theme/window-glass true
    setkey /org/gnome/shell/enabled-extensions "['pulsar-theme@arclight.digital']"
    export PULSAR_THEME_FAKE_SHELL_EXT="${BATS_TEST_TMPDIR}/ext"
    css="$XDG_CONFIG_HOME/gtk-4.0/gtk.css"
}
reply() {
    echo "({'uuid': <'pulsar-theme@arclight.digital'>, 'type': <2.0>, 'state': <$1>, 'enabled': <${2:-true}>, 'error': <'${3:-}'>, 'hasPrefs': <true>},)" > "${PULSAR_THEME_FAKE_SHELL_EXT}.new"
    mv "${PULSAR_THEME_FAKE_SHELL_EXT}.new" "$PULSAR_THEME_FAKE_SHELL_EXT"
}

@test "glass: windows go solid while the Shell has the extension failed" {
    glass_env
    reply 1.0
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    grep -q 'pulsar window-glass: on' "$css"
    grep -q -- '--window-bg-color: alpha(#[0-9a-f]*, 0.8);' "$css"
    # the login check, with the extension failed
    reply 3.0 true 'TypeError: this._glass is undefined'
    python3 "$ENGINE" window-glass --login >/dev/null
    grep -q 'pulsar window-glass: off' "$css"
    grep -q -- '--window-bg-color: #[0-9a-f]*;' "$css"
    if grep -q 'alpha(#[0-9a-f]*, 0.8);' "$css"; then false; fi
    # solid windows need nothing put back
    ! grep -q 'floating-bar' "$css" || false
    # loaded again: the extension's own check puts the glass back
    reply 1.0
    python3 "$ENGINE" window-glass --if-stale >/dev/null
    grep -q 'pulsar window-glass: on' "$css"
    # nothing wrong: the login check leaves gtk.css alone
    before=$(stat -c %Y.%i "$css")
    python3 "$ENGINE" window-glass --login >/dev/null
    [ "$(stat -c %Y.%i "$css")" = "$before" ]
    # out of date counts as failed; a theme set meanwhile writes solid too
    reply 4.0
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    grep -q 'pulsar window-glass: off' "$css"
    # no Shell to ask (before it starts): trust the settings
    rm "$PULSAR_THEME_FAKE_SHELL_EXT"
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    grep -q 'pulsar window-glass: on' "$css"
}

# GNOME 51's loadExtension sets 3 first ("Default to error, we set success
# as the last step") and holds it while extension.js imports; only a real
# failure fills in 'error'.
@test "glass: at login, a 3 with no error is a load under way, waited out" {
    glass_env
    reply 1.0
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    grep -q 'pulsar window-glass: on' "$css"
    reply 3.0
    # a theme set mid-load keeps the glass
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    grep -q 'pulsar window-glass: on' "$css"
    ( sleep 2; reply 1.0 ) &
    PULSAR_THEME_SHELL_WAIT=20 python3 "$ENGINE" window-glass --login >/dev/null
    wait
    grep -q 'pulsar window-glass: on' "$css"
    # one that never finishes loading draws nothing either
    reply 3.0
    PULSAR_THEME_SHELL_WAIT=2 python3 "$ENGINE" window-glass --login >/dev/null
    grep -q 'pulsar window-glass: off' "$css"
}

# 6 is where an extension that is not enabled stays for good (switched off,
# or disable-user-extensions); only an enabled one is on its way from it.
@test "glass: at login, a switched-off extension is settled, not waited on" {
    glass_env
    reply 1.0
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    grep -q 'pulsar window-glass: on' "$css"
    setkey /org/gnome/shell/disabled-extensions "['pulsar-theme@arclight.digital']"
    reply 6.0 false
    SECONDS=0
    PULSAR_THEME_SHELL_WAIT=20 python3 "$ENGINE" window-glass --login >/dev/null
    [ "$SECONDS" -lt 10 ]
    grep -q 'pulsar window-glass: off' "$css"
    # switched on again: 6 while enabled is on its way, and is waited for
    # (here to a failure, which keeps the windows solid)
    setkey /org/gnome/shell/disabled-extensions "[]"
    reply 6.0 true
    ( sleep 2; reply 3.0 true 'TypeError: this._glass is undefined' ) &
    PULSAR_THEME_SHELL_WAIT=20 python3 "$ENGINE" window-glass --login >/dev/null
    wait
    grep -q 'pulsar window-glass: off' "$css"
}

@test "exactly one override sets enabled-extensions, with both extensions" {
    cd "${REPO}/system_files/usr/share/glib-2.0/schemas"
    [ "$(grep -l '^enabled-extensions=' ./*.override | wc -l)" -eq 1 ]
    grep -q "^enabled-extensions=.*'gamescale@arclight.digital'.*'pulsar-theme@arclight.digital'" zz1-pulsar-theme.gschema.override
}

@test "the extension's effects: its schema, every key on by default, and every screen that shows them" {
    ext="${REPO}/system_files/usr/share/gnome-shell/extensions/pulsar-theme@arclight.digital"
    xml="${REPO}/system_files/usr/share/glib-2.0/schemas/org.gnome.shell.extensions.pulsar-theme.gschema.xml"
    [ "$(jq -r '."settings-schema"' "${ext}/metadata.json")" = org.gnome.shell.extensions.pulsar-theme ]
    grep -q 'id="org.gnome.shell.extensions.pulsar-theme"' "$xml"
    for k in glass window-glass lighting power-on glow focus-brackets; do
        python3 - "$xml" "$k" <<'PY'
import sys, xml.etree.ElementTree as ET
key = ET.parse(sys.argv[1]).find(f".//key[@name='{sys.argv[2]}']")
assert key is not None and key.get("type") == "b" and key.findtext("default").strip() == "true", sys.argv[2]
PY
        grep -q "'${k}'" "${ext}/prefs.js"
        grep -q "\"${k}\"" "${REPO}/scripts/pulsar-settings"
    done
    # glass off while gaming (off by default) and in Power Saver (on), on
    # both screens with the same words
    for kd in glass-off-gaming:false glass-off-power-saver:true; do
        k=${kd%%:*}
        python3 - "$xml" "$k" "${kd#*:}" <<'PY'
import sys, xml.etree.ElementTree as ET
key = ET.parse(sys.argv[1]).find(f".//key[@name='{sys.argv[2]}']")
assert key is not None and key.get("type") == "b" and key.findtext("default").strip() == sys.argv[3], sys.argv[2]
PY
        grep -q "'${k}'" "${ext}/prefs.js"
        grep -q "\"${k}\"" "${REPO}/scripts/pulsar-settings"
        grep -q "'${k}'" "${ext}/glass.js"
    done
    for words in 'Disable glass when gaming' \
                 'Glass and lighting turn off while a game runs with GameMode' \
                 'Disable glass in Power Saver' \
                 'Glass and lighting turn off while the power mode is Power Saver'; do
        grep -qF "'${words}'" "${ext}/prefs.js"
        grep -qF "\"${words}\"" "${REPO}/scripts/pulsar-settings"
    done
    # the tint slider: a 0..1 double, on both screens
    grep -q '<key name="glass-tint" type="d">' "$xml"
    grep -q '<range min="0.0" max="1.0"/>' "$xml"
    grep -q "'glass-tint'" "${ext}/prefs.js"
    grep -q '"glass-tint"' "${REPO}/scripts/pulsar-settings"
    # the classes glass.js toggles are the ones the Shell sheet keys off
    for c in pulsar-glass pulsar-lit; do
        grep -q "'${c}'" "${ext}/glass.js"
        grep -q "\.${c} " "${PULSAR_THEME_TEMPLATES}/gnome-shell.css"
    done
    # Glow's rules live in their own template, which the engine appends
    grep -q "'pulsar-glow'" "${ext}/glass.js"
    grep -q "\.pulsar-glow " "${PULSAR_THEME_TEMPLATES}/gnome-shell-glow.css"
}

@test "every theme's wallpapers are named .jxl or are brand files" {
    run grep -rhE '^(dark|light) = ' "$PULSAR_THEME_PATH"
    [ "$status" -eq 0 ]
    ! printf '%s\n' "$output" | grep -oE '"[^"]+"' | grep -vE '\.jxl"$|^"/usr/share/backgrounds/pulsar/'
}

# --- review regressions. These drive the engine for real against a JSON
# stand-in for dconf (PULSAR_THEME_FAKE_DCONF), so they never reach a session
# bus and can never write the dconf of whoever runs them.

fake_dconf() {
    export PULSAR_THEME_FAKE_DCONF="${BATS_TEST_TMPDIR}/dconf.json"
    echo '{}' > "$PULSAR_THEME_FAKE_DCONF"
}
key() { python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get(sys.argv[2], ""))' "$PULSAR_THEME_FAKE_DCONF" "$1"; }
setkey() { python3 -c 'import json,sys; f=sys.argv[1]; d=json.load(open(f)); d[sys.argv[2]]=sys.argv[3]; json.dump(d, open(f, "w"))' "$PULSAR_THEME_FAKE_DCONF" "$1" "$2"; }

@test "revert takes back only the managed block and our keys, keeping later user edits" {
    fake_dconf
    mkdir -p "$XDG_CONFIG_HOME/gtk-4.0" "$XDG_CONFIG_HOME/btop"
    echo '/* mine */' > "$XDG_CONFIG_HOME/gtk-4.0/gtk.css"
    printf 'color_theme = "Default"\nupdate_ms = 1500\n' > "$XDG_CONFIG_HOME/btop/btop.conf"
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    grep -q 'pulsar-theme (managed' "$XDG_CONFIG_HOME/gtk-4.0/gtk.css"
    # the user keeps living in these files after theming
    echo 'window { opacity: 1; }' >> "$XDG_CONFIG_HOME/gtk-4.0/gtk.css"
    sed -i 's/update_ms = 1500/update_ms = 500/' "$XDG_CONFIG_HOME/btop/btop.conf"
    python3 "$ENGINE" revert --to image >/dev/null
    grep -q '/\* mine \*/' "$XDG_CONFIG_HOME/gtk-4.0/gtk.css"
    grep -q 'opacity: 1' "$XDG_CONFIG_HOME/gtk-4.0/gtk.css"
    ! grep -q 'pulsar-theme' "$XDG_CONFIG_HOME/gtk-4.0/gtk.css"
    grep -qx 'update_ms = 500' "$XDG_CONFIG_HOME/btop/btop.conf"
    grep -qx 'color_theme = "Default"' "$XDG_CONFIG_HOME/btop/btop.conf"
    ! grep -q theme_background "$XDG_CONFIG_HOME/btop/btop.conf"
    # a gtk-3.0/gtk.css that did not exist before is gone again
    [ ! -e "$XDG_CONFIG_HOME/gtk-3.0/gtk.css" ]
}

@test "revert leaves a key the user changed after theming alone" {
    fake_dconf
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    setkey /org/gnome/desktop/interface/accent-color "'red'"
    python3 "$ENGINE" revert --to image >/dev/null
    [ "$(key /org/gnome/desktop/interface/accent-color)" = "'red'" ]
}

@test "revert keeps Ptyxis profiles, including one created since" {
    command -v ptyxis >/dev/null || [ -x /usr/bin/ptyxis ] || skip "no ptyxis here; the ptyxis target is unavailable"
    fake_dconf
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    u=$(key /org/gnome/Ptyxis/profile-uuids | tr -d "[]' ")
    setkey /org/gnome/Ptyxis/profile-uuids "['${u}', 'made-since']"
    python3 "$ENGINE" revert --to image >/dev/null
    [[ "$(key /org/gnome/Ptyxis/profile-uuids)" == *made-since* ]]
    [ -z "$(key "/org/gnome/Ptyxis/Profiles/${u}/palette")" ]
}

@test "a two-variant theme never touches Dark Style" {
    fake_dconf
    setkey /org/gnome/desktop/interface/color-scheme "'default'"
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    [ "$(key /org/gnome/desktop/interface/color-scheme)" = "'default'" ]
    run python3 "$ENGINE" render pulsar "${BATS_TEST_TMPDIR}/r"
    ! [[ "$output" == *color-scheme* ]]
    # an explicit --variant is the user asking, so that one does write it
    python3 "$ENGINE" set pulsar --variant dark --no-restart >/dev/null
    [ "$(key /org/gnome/desktop/interface/color-scheme)" = "'prefer-dark'" ]
}

@test "init leaves an account with its own accent alone, and never runs twice" {
    fake_dconf
    setkey /org/gnome/desktop/interface/accent-color "'red'"
    python3 "$ENGINE" init >/dev/null
    grep -q '"skipped"' "$XDG_STATE_HOME/pulsar-theme/init.json"
    [ "$(key /org/gnome/desktop/interface/accent-color)" = "'red'" ]
    [ ! -e "$XDG_CONFIG_HOME/gtk-4.0/gtk.css" ]
    run python3 "$ENGINE" init
    [[ "$output" == *"already done"* ]]
}

@test "init after an interrupted init finishes the job instead of calling it customised" {
    fake_dconf
    # the killed run: the engine's own writes landed, no final stamp
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    : > "$XDG_STATE_HOME/pulsar-theme/init.pending"
    python3 "$ENGINE" init >/dev/null
    grep -q '"applied"' "$XDG_STATE_HOME/pulsar-theme/init.json"
    [ ! -e "$XDG_STATE_HOME/pulsar-theme/init.pending" ]
}

@test "the engine's own earlier writes do not count as customisation" {
    fake_dconf
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    python3 "$ENGINE" init >/dev/null
    grep -q '"applied"' "$XDG_STATE_HOME/pulsar-theme/init.json"
}

@test "the image sets no theme colours as defaults, only the extensions" {
    f="${REPO}/system_files/usr/share/glib-2.0/schemas/zz1-pulsar-theme.gschema.override"
    ! grep -q '^accent-color=' "$f"
    ! grep -q '^style-scheme=' "$f"
    grep -q '^enabled-extensions=' "$f"
}

@test "--with flatpak is a full switch: stale files go and the target stays on" {
    fake_dconf
    python3 "$ENGINE" set pulsar --with flatpak --no-restart >/dev/null
    st="$XDG_STATE_HOME/pulsar-theme/current.json"
    grep -q '"flatpak"' "$st"
    grep -q 'pulsar-pulsar.xml' "$st"
    python3 "$ENGINE" set gruvbox --with flatpak --no-restart >/dev/null
    [ ! -e "$XDG_DATA_HOME/gtksourceview-5/styles/pulsar-pulsar.xml" ]
    python3 "$ENGINE" bg-next >/dev/null
    grep -q '"flatpak"' "$st"
    python3 "$ENGINE" next >/dev/null
    grep -q '"flatpak"' "$st"
}

@test "names with & and quotes survive into TOML and the editor scheme" {
    printf 'system: "base16"\nname: \047Tom & "Jerry"\047\nauthor: "A <b> & c"\nvariant: "dark"\npalette:\n' > "${BATS_TEST_TMPDIR}/s.yaml"
    i=0
    for c in 1d1f21 282a2e 373b41 969896 b4b7b4 c5c8c6 e0e0e0 ffffff cc6666 de935f f0c674 b5bd68 8abeb7 81a2be b294bb a3685a; do
        printf '  base0%X: "#%s"\n' "$i" "$c" >> "${BATS_TEST_TMPDIR}/s.yaml"
        i=$((i + 1))
    done
    python3 "$ENGINE" import base16 "${BATS_TEST_TMPDIR}/s.yaml" --name tj --into "${BATS_TEST_TMPDIR}/themes" >/dev/null
    PULSAR_THEME_PATH="${BATS_TEST_TMPDIR}/themes" run python3 "$ENGINE" list
    [[ "$output" == *'Tom & "Jerry"'* ]]
    PULSAR_THEME_PATH="${BATS_TEST_TMPDIR}/themes" python3 "$ENGINE" render tj "${BATS_TEST_TMPDIR}/r" >/dev/null
    python3 -c 'import sys, xml.etree.ElementTree as E; E.parse(sys.argv[1])' \
        "${BATS_TEST_TMPDIR}/r/.local/share/gtksourceview-5/styles/pulsar-tj.xml"
}

@test "theme is found after global flags too, and --json before it reaches the engine" {
    # --json is honored or refused, never dropped: the engine decides
    PULSAR_THEME_ENGINE="$STUB" run "$PULSAR" --json theme current
    [ "$status" -eq 0 ]
    [ "$output" = "current|--json|" ]
    PULSAR_THEME_ENGINE="$STUB" run "$PULSAR" --no-logo theme set nord --json
    [ "$output" = "set|nord|--json|" ]
}

@test "nothing imports the engine through the deprecated load_module" {
    ! grep -rn 'load_module(' "${REPO}/scripts" "${REPO}/tests/theme-gate"
}

@test "Dracula and Alucard are separate one-sided themes, and choosing one sets Dark Style" {
    fake_dconf
    setkey /org/gnome/desktop/interface/color-scheme "'prefer-dark'"
    python3 "$ENGINE" set alucard --no-restart >/dev/null
    [ "$(key /org/gnome/desktop/interface/color-scheme)" = "'default'" ]
    python3 "$ENGINE" set dracula --no-restart >/dev/null
    [ "$(key /org/gnome/desktop/interface/color-scheme)" = "'prefer-dark'" ]
    run python3 "$ENGINE" audit dracula alucard
    [ "$status" -eq 0 ]
}

onemode() { python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d["mode"], d["name"], d["pinned"])' \
    "$XDG_STATE_HOME/pulsar-theme/shell/one-mode.json"; }

@test "a one-mode theme tells the Shell extension its mode; a two-mode theme and revert take it back" {
    fake_dconf
    lock="$XDG_STATE_HOME/pulsar-theme/shell/one-mode.json"
    python3 "$ENGINE" set dracula --no-restart >/dev/null
    [ "$(onemode)" = "dark Dracula False" ]
    python3 "$ENGINE" set alucard --no-restart >/dev/null
    [ "$(onemode)" = "light Alucard False" ]
    python3 "$ENGINE" set nord --no-restart >/dev/null
    [ ! -e "$lock" ]
    # --variant pins a two-mode theme to one: the toggle has nothing to swap to either
    python3 "$ENGINE" set nord --variant light --no-restart >/dev/null
    [ "$(onemode)" = "light Nord True" ]
    python3 "$ENGINE" set dracula --no-restart >/dev/null
    python3 "$ENGINE" revert --to image >/dev/null
    [ ! -e "$lock" ]
}

@test "every shipped theme's mode count matches what it tells the extension" {
    out="${BATS_TEST_TMPDIR}/render"
    for f in "${PULSAR_THEME_PATH}"/*/theme.toml; do
        t=$(basename "$(dirname "$f")")
        rm -rf "$out"
        python3 "$ENGINE" render "$t" "$out" >/dev/null
        modes=$(grep -cE '^\[(dark|light)\]' "$f")
        if [ "$modes" -eq 1 ]; then
            grep -q "\"mode\": \"$(grep -oE '^\[(dark|light)\]' "$f" | tr -d '[]')\"" \
                "$out/.local/state/pulsar-theme/shell/one-mode.json"
        else
            [ ! -e "$out/.local/state/pulsar-theme/shell/one-mode.json" ]
        fi
    done
}

@test "follow-scheme leaves a one-mode theme and the scheme alone after a Dark Style flip" {
    fake_dconf
    python3 "$ENGINE" set dracula --no-restart >/dev/null
    before=$(cat "$XDG_CONFIG_HOME/gtk-3.0/gtk.css" "$XDG_STATE_HOME/pulsar-theme/shell/"*.css | sha256sum)
    setkey /org/gnome/desktop/interface/color-scheme "'default'"
    python3 "$ENGINE" follow-scheme >/dev/null
    [ "$(cat "$XDG_CONFIG_HOME/gtk-3.0/gtk.css" "$XDG_STATE_HOME/pulsar-theme/shell/"*.css | sha256sum)" = "$before" ]
    [ "$(key /org/gnome/desktop/interface/color-scheme)" = "'default'" ]
    [ "$(onemode)" = "dark Dracula False" ]
}

@test "revert keeps a btop theme the user picked after theming" {
    fake_dconf
    mkdir -p "$XDG_CONFIG_HOME/btop"
    printf 'color_theme = "Default"\n' > "$XDG_CONFIG_HOME/btop/btop.conf"
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    sed -i 's|^color_theme = .*|color_theme = "gruvbox_dark"|' "$XDG_CONFIG_HOME/btop/btop.conf"
    python3 "$ENGINE" revert --to image >/dev/null
    grep -qx 'color_theme = "gruvbox_dark"' "$XDG_CONFIG_HOME/btop/btop.conf"
}

@test "a keyfile the engine created is gone after revert, not left as an empty group" {
    fake_dconf
    python3 "$ENGINE" set pulsar --with flatpak --no-restart >/dev/null
    [ -s "$XDG_DATA_HOME/flatpak/overrides/global" ]
    python3 "$ENGINE" revert --to image >/dev/null
    [ ! -e "$XDG_DATA_HOME/flatpak/overrides/global" ]
}

@test "flatpak is on by default, and --without keeps it off until --with" {
    fake_dconf
    st="$XDG_STATE_HOME/pulsar-theme/current.json"
    has() { python3 -c 'import json,sys; sys.exit(0 if "flatpak" in json.load(open(sys.argv[1]))["targets"] else 1)' "$st"; }
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    has
    [ -s "$XDG_DATA_HOME/flatpak/overrides/global" ]
    python3 "$ENGINE" set nord --without flatpak --no-restart >/dev/null
    ! has
    python3 "$ENGINE" set gruvbox --no-restart >/dev/null
    ! has
    python3 "$ENGINE" set gruvbox --with flatpak --no-restart >/dev/null
    has
    python3 "$ENGINE" set nord --no-restart >/dev/null
    has
}

@test "init writes no pending marker when it decides to leave an account alone" {
    fake_dconf
    setkey /org/gnome/desktop/interface/accent-color "'red'"
    python3 "$ENGINE" init >/dev/null
    [ ! -e "$XDG_STATE_HOME/pulsar-theme/init.pending" ]
    grep -q '"skipped"' "$XDG_STATE_HOME/pulsar-theme/init.json"
}

@test "restart-apps --ids looks only at the named apps" {
    run python3 "$ENGINE" restart-apps --ids org.example.NotRunning --json
    [ "$status" -eq 0 ]
    [ "$output" = '{"restart": [], "manual": []}' ]
}

@test "the engine loads through the one shared loader" {
    run python3 -c 'import sys; sys.path.insert(0, sys.argv[1]); import pulsar_theme_engine as m; e = m.load(); print(len(e.ordered_themes()))' "${REPO}/scripts"
    [ "$status" -eq 0 ]
    [ "$output" -ge 16 ]
    [ "$(grep -l 'def _load_engine\|SourceFileLoader(' "${REPO}"/scripts/* "${REPO}"/tests/theme-gate/*.py | grep -vc pulsar_theme_engine.py)" -eq 0 ]
}

@test "the Rust engine's library is held to what the Python engine answers today" {
    # rust/pulsar-theme/tests/api.rs expects golden.json's answers from the
    # library; this holds golden.json to the Python engine, on the fixture
    # themes, which are the shipped ones
    run python3 "${REPO}/rust/pulsar-theme/tests/api/golden.py" --check --engine "${REPO}/scripts/pulsar-theme"
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    diff -r -x backgrounds "${REPO}/rust/pulsar-theme/tests/fixtures/themes" "${REPO}/system_files/usr/share/pulsar/themes"
}

@test "the build's theme scripts and the gate take the engine from its Rust library" {
    for s in render-theme-wallpapers.py build-themes.py; do
        grep -qx 'import pulsar_theme_data as pt  # noqa: E402' "${REPO}/scripts/$s"
        ! grep -q 'pulsar_theme_engine' "${REPO}/scripts/$s" || false
    done
    ! grep -q 'pulsar_theme_engine' "${REPO}/tests/theme-gate/scenario.py" || false
    grep -qF 'subprocess.run([PT[0] + "-data"]' "${REPO}/tests/theme-gate/scenario.py"
    load image-steps
    image_installs_rust pulsar-theme-data
}

@test "pulsar_theme_data builds the checkout's engine in the rust stage's toolchain" {
    run python3 -c 'import sys; sys.path.insert(0, sys.argv[1]); import pulsar_theme_data as d; print(d.toolchain()); print(" ".join(d.command("/T")))' "${REPO}/scripts"
    [ "$status" -eq 0 ]
    want=$(sed -n 's/^FROM \(ghcr.io\/arclight-digital\/pulsar-rust@sha256:[0-9a-f]*\) AS rust$/\1/p' "${REPO}/Containerfile")
    [ -n "$want" ]
    [ "${lines[0]}" = "$want" ]
    repo=$(cd "${REPO}" && pwd -P)
    [[ "${lines[1]}" == "podman run --rm -i --network none --ulimit core=0 "* ]]
    [[ "${lines[1]}" == *" -v ${repo}:${repo}:ro -v /T:/target "* ]]
    [[ "${lines[1]}" == *" -w ${repo}/rust ${want} sh -c cargo build --offline --locked "*"exec /target/debug/pulsar-theme-data" ]]
}

@test "pulsar_theme_data hands the scripts the engine's answers and raises its errors" {
    # a stand-in pulsar-theme-data (PULSAR_THEME_DATA): one answer a line
    printf '#!/bin/sh\nwhile read -r l; do case "$l" in\n*Color.parse*) echo %s;;\n*Theme*) echo %s;;\nesac; done\n' \
        "'{\"ok\": {\"r\": 0.5, \"g\": 0.25, \"b\": 1.0, \"hex\": \"#8040ff\"}}'" \
        "'{\"error\": \"ValueError: bad slug\"}'" > "${BATS_TEST_TMPDIR}/data"
    chmod +x "${BATS_TEST_TMPDIR}/data"
    PULSAR_THEME_DATA="${BATS_TEST_TMPDIR}/data" run python3 - "${REPO}/scripts" <<'PY'
import sys
sys.path.insert(0, sys.argv[1])
import pulsar_theme_data as pt
c = pt.Color.parse("#8040ff")
print(c.r, c.g, c.b, c.hex)
try:
    pt.Theme("/nowhere/theme.toml")
except pt.EngineError as e:
    print("raised", e)
PY
    [ "$status" -eq 0 ]
    [ "${lines[0]}" = "0.5 0.25 1.0 #8040ff" ]
    [ "${lines[1]}" = "raised ValueError: bad slug" ]
}

@test "the gate fails when no report is written" {
    grep -q 'no gate-report.json was written' "${REPO}/tests/theme-gate/gate.sh"
}

@test "the phosphor themes keep every ANSI colour telling its meaning apart" {
    run python3 - "$ENGINE" <<'PY'
import sys
sys.path.insert(0, sys.argv[1].rsplit("/", 1)[0])
import pulsar_theme_engine as m
e = m.load(sys.argv[1])
bad = []
for slug in ("phosphor", "amber"):
    v = e.load_theme(slug).variants["dark"]
    names = ["red", "green", "yellow", "blue", "magenta", "cyan"]
    for i, a in enumerate(names):
        for b in names[i + 1:]:
            la, lb = v[a].oklab(), v[b].oklab()
            d = sum((x - y) ** 2 for x, y in zip(la, lb)) ** 0.5
            if d < 0.08:
                bad.append(f"{slug}: {a}/{b} only {d:.3f} apart")
print("\n".join(bad))
sys.exit(1 if bad else 0)
PY
    [ "$status" -eq 0 ]
    run python3 "$ENGINE" audit phosphor amber
    [ "$status" -eq 0 ]
}

@test "the glass rim's warning and alert lights never read as the accent, in any theme" {
    fake_dconf
    # measured on what the Shell sheet actually carries, in OKLab's a/b plane
    # (a glow's lightness is its own, so only hue and chroma tell it apart)
    run python3 - "$ENGINE" "${BATS_TEST_TMPDIR}/lights" <<'PY'
import math, re, subprocess, sys
sys.path.insert(0, sys.argv[1].rsplit("/", 1)[0])
import pulsar_theme_engine as m
e = m.load(sys.argv[1])
bad = []
for slug, t in e.ordered_themes():
    out = f"{sys.argv[2]}/{slug}"
    subprocess.run([sys.executable, sys.argv[1], "render", slug, out], check=True, capture_output=True)
    for mode, v in t.variants.items():
        css = open(f"{out}/.local/state/pulsar-theme/shell/gnome-shell-{mode}.css").read()
        rule = re.search(r"-pulsar-light: (#\w+); -pulsar-light-neutral: #\w+;\s*"
                         r"-pulsar-light-warn: (#\w+); -pulsar-light-alert: (#\w+);", css)
        if not rule:
            bad.append(f"{slug} {mode}: no light rule in the Shell sheet")
            continue
        acc, warn, alert = (e.Color.parse(x).oklab() for x in rule.groups())
        for name, c in (("warn", warn), ("alert", alert)):
            gap = math.hypot(c[1] - acc[1], c[2] - acc[2])
            if gap < 0.08:
                bad.append(f"{slug} {mode}: {name} light only {gap:.3f} from the accent")
print("\n".join(bad))
sys.exit(1 if bad else 0)
PY
    [ "$status" -eq 0 ]
}

@test "a theme whose red and orange are clear of its accent keeps them as its lights" {
    run python3 - "$ENGINE" <<'PY'
import sys
sys.path.insert(0, sys.argv[1].rsplit("/", 1)[0])
import pulsar_theme_engine as m
e = m.load(sys.argv[1])
for slug in ("pulsar", "nord", "everforest", "tokyo-night"):
    for mode, v in e.load_theme(slug).variants.items():
        assert v["light_warn"].hex == v["orange"].hex, (slug, mode)
        assert v["light_alert"].hex == v["red"].hex, (slug, mode)
# the ones whose accent IS a signal color move off it
g = e.load_theme("gruvbox").variants["dark"]
assert g["light_warn"].hex != g["orange"].hex and g["light_alert"].hex != g["red"].hex
o = e.load_theme("oxocarbon").variants["light"]
assert o["light_alert"].hex != o["red"].hex
PY
    [ "$status" -eq 0 ]
}

@test "no chromatic accent maps to GNOME's grey slate, and each maps to its own hue" {
    run python3 - "$ENGINE" <<'PY'
import math, sys
sys.path.insert(0, sys.argv[1].rsplit("/", 1)[0])
import pulsar_theme_engine as m
e = m.load(sys.argv[1])
hue = lambda c: math.degrees(math.atan2(c.oklab()[2], c.oklab()[1])) % 360
bad = []
for slug, t in e.ordered_themes():
    for mode, v in t.variants.items():
        if "gnome_accent" in t.raw or "gnome_accent" in t.raw[mode]:
            continue   # the theme's own choice
        acc = v["accent"]
        _, a, b = acc.oklab()
        if math.hypot(a, b) >= 0.04 and v.gnome_accent == "slate":
            bad.append(f"{slug} {mode}: {acc.hex} is slate")
        # no other GNOME accent is nearer in hue than the one chosen
        if v.gnome_accent != "slate":
            gap = lambda n: min(abs(hue(acc) - hue(e.Color.parse(e.GNOME_ACCENTS[n]))),
                                360 - abs(hue(acc) - hue(e.Color.parse(e.GNOME_ACCENTS[n]))))
            best = min((n for n in e.GNOME_ACCENTS if n != "slate"), key=gap)
            if best != v.gnome_accent:
                bad.append(f"{slug} {mode}: {acc.hex} is {v.gnome_accent}, nearer {best}")
# the ones that came out grey before
want = {("kanagawa", "dark"): "blue", ("kanagawa", "light"): "blue", ("nord", "light"): "blue",
        ("rose-pine", "dark"): "purple", ("rose-pine", "light"): "purple"}
for (slug, mode), name in want.items():
    got = e.load_theme(slug).variants[mode].gnome_accent
    if got != name:
        bad.append(f"{slug} {mode}: {got}, not {name}")
# a grey accent is still slate
if e.nearest_gnome_accent(e.Color.parse("#808890")) != "slate":
    bad.append("a grey accent is not slate")
print("\n".join(bad))
sys.exit(1 if bad else 0)
PY
    [ "$status" -eq 0 ]
}

@test "gnome_accent in theme.toml overrides the derived one, per variant or for both" {
    fake_dconf
    mkdir -p "$HOME/t/both" "$HOME/t/one"
    printf 'name = "B"\ngnome_accent = "slate"\n[dark]\nbackground = "#101010"\nforeground = "#e0e0e0"\naccent = "#3584e4"\n[light]\nbackground = "#f0f0f0"\nforeground = "#101010"\naccent = "#3584e4"\ngnome_accent = "teal"\n' > "$HOME/t/both/theme.toml"
    printf 'name = "O"\n[dark]\nbackground = "#101010"\nforeground = "#e0e0e0"\naccent = "#3584e4"\ngnome_accent = "mauve"\n' > "$HOME/t/one/theme.toml"
    run python3 - "$ENGINE" "$HOME/t" <<'PY'
import sys
sys.path.insert(0, sys.argv[1].rsplit("/", 1)[0])
import pulsar_theme_engine as m
e = m.load(sys.argv[1])
t = e.load_theme(sys.argv[2] + "/both")
assert t.variants["dark"].gnome_accent == "slate", t.variants["dark"].gnome_accent
assert t.variants["light"].gnome_accent == "teal", t.variants["light"].gnome_accent
try:
    e.load_theme(sys.argv[2] + "/one")
except ValueError as x:
    assert "mauve" in str(x)
else:
    sys.exit("an unknown gnome_accent loaded")
PY
    [ "$status" -eq 0 ]
}

@test "--without flatpak removes the entries the engine added, and only those" {
    fake_dconf
    f="$XDG_DATA_HOME/flatpak/overrides/global"
    mkdir -p "$(dirname "$f")"
    printf '[Context]\nfilesystems=xdg-download;\n' > "$f"
    python3 "$ENGINE" set pulsar --with flatpak --no-restart >/dev/null
    grep -q 'xdg-config/gtk-4.0:ro' "$f"
    python3 "$ENGINE" set pulsar --without flatpak --no-restart >/dev/null
    ! grep -q 'xdg-config/gtk' "$f"
    grep -q '^filesystems=xdg-download;$' "$f"
}

@test "--without flatpak deletes an override file the engine created" {
    fake_dconf
    f="$XDG_DATA_HOME/flatpak/overrides/global"
    python3 "$ENGINE" set pulsar --with flatpak --no-restart >/dev/null
    [ -s "$f" ]
    python3 "$ENGINE" set pulsar --without flatpak --no-restart >/dev/null
    [ ! -e "$f" ]
}

@test "revert keeps the user's own empty and comment-only keyfile groups" {
    fake_dconf
    f="$XDG_DATA_HOME/flatpak/overrides/global"
    mkdir -p "$(dirname "$f")"
    printf '# my overrides\n[Environment]\n\n[Session Bus Policy]\n# nothing yet\n' > "$f"
    python3 "$ENGINE" set pulsar --with flatpak --no-restart >/dev/null
    python3 "$ENGINE" revert --to image >/dev/null
    grep -qx '# my overrides' "$f"
    grep -qx '\[Environment\]' "$f"
    grep -qx '\[Session Bus Policy\]' "$f"
    grep -qx '# nothing yet' "$f"
    ! grep -q '\[Context\]' "$f"
}

@test "a non-UTF-8 btop.conf survives set and revert byte for byte" {
    fake_dconf
    mkdir -p "$XDG_CONFIG_HOME/btop"
    printf 'color_theme = "Default"\nlabel = caf\xe9\n' > "$XDG_CONFIG_HOME/btop/btop.conf"
    cp "$XDG_CONFIG_HOME/btop/btop.conf" "${BATS_TEST_TMPDIR}/orig"
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    grep -qa $'caf\xe9' "$XDG_CONFIG_HOME/btop/btop.conf"
    python3 "$ENGINE" revert --to image >/dev/null
    cmp "$XDG_CONFIG_HOME/btop/btop.conf" "${BATS_TEST_TMPDIR}/orig"
}

@test "a commit killed before its bookkeeping still counts as the engine's own write" {
    fake_dconf
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    man="$XDG_STATE_HOME/pulsar-theme/baseline/manifest.json"
    # simulate the kill window: the keys landed, `wrote` did not
    python3 - "$man" <<'PY'
import json, sys
m = json.load(open(sys.argv[1]))
m["inflight"] = {"/org/gnome/desktop/interface/accent-color": m["wrote"].pop("/org/gnome/desktop/interface/accent-color")}
json.dump(m, open(sys.argv[1], "w"))
PY
    : > "$XDG_STATE_HOME/pulsar-theme/init.pending"
    rm -f "$XDG_STATE_HOME/pulsar-theme/init.pending"
    run python3 "$ENGINE" init
    grep -q '"applied"' "$XDG_STATE_HOME/pulsar-theme/init.json"
    python3 "$ENGINE" revert --to image >/dev/null
    [ -z "$(key /org/gnome/desktop/interface/accent-color)" ]
}

@test "a theme that does not parse lists last and next/prev skip it" {
    fake_dconf
    d="${BATS_TEST_TMPDIR}/themes"
    cp -r "$PULSAR_THEME_PATH" "$d"
    mkdir -p "$d/aaa-broken"; echo 'not = [valid' > "$d/aaa-broken/theme.toml"
    PULSAR_THEME_PATH="$d" run python3 "$ENGINE" list
    [[ "$(printf '%s\n' "$output" | tail -1)" == '! aaa-broken'* ]]
    PULSAR_THEME_PATH="$d" python3 "$ENGINE" set alucard --no-restart >/dev/null
    PULSAR_THEME_PATH="$d" python3 "$ENGINE" next >/dev/null
    grep -q '"theme": "pulsar"' "$XDG_STATE_HOME/pulsar-theme/current.json"
}

@test "no baked scanline raster in either wallpaper shader" {
    ! grep -n 'gl_FragCoord.y \* 2.0944' "${REPO}/assets/shaders/theme.frag" "${REPO}/assets/shaders/pulsar.frag" \
        "${REPO}"/assets/shaders/looks/*.glsl
}

@test "every look is its own file, in looks.json, with its own effect" {
    d="${REPO}/assets/shaders/looks"
    # looks.json: eight looks in u_look order; every file it lists exists
    [ "$(python3 -c 'import json,sys; print(" ".join(json.load(open(sys.argv[1]))["looks"]))' "$d/looks.json")" \
      = "nebula leak satin holo relief tide orbit beacon" ]
    for n in $(python3 -c 'import json,sys; print(" ".join(json.load(open(sys.argv[1]))["files"]))' "$d/looks.json"); do
        [ -s "$d/$n.glsl" ]
    done
    # the first three keep a brand half (pulsar.frag defines BRAND) and a theme half
    grep -q '^#define BRAND' "${REPO}/assets/shaders/pulsar.frag"
    ! grep -q '^#define BRAND' "${REPO}/assets/shaders/theme.frag"
    for n in nebula leak holo; do grep -q '^#ifdef BRAND' "$d/$n.glsl"; grep -q '^#else' "$d/$n.glsl"; done
    # each look's signature effect lives in its own file
    grep -q 'lattice' "$d/nebula.glsl"; grep -q 'rays' "$d/leak.glsl"; grep -q 'sheen' "$d/satin.glsl"
    grep -q 'film' "$d/holo.glsl"; grep -q 'isIndex' "$d/relief.glsl"; grep -q 'cellEdge' "$d/tide.glsl"
    grep -q 'ring' "$d/orbit.glsl"; grep -q 'sweep' "$d/beacon.glsl"
    # and the entries keep no look's code: only its dispatch
    ! grep -q 'beamRGB\|holoRamp\|fbm(p + 3.0' "${REPO}/assets/shaders/pulsar.frag" "${REPO}/assets/shaders/theme.frag"
}

@test "both renderers read the looks and assemble the shader from looks.json" {
    for r in render-wallpapers.py render-theme-wallpapers.py; do
        grep -q 'looks.json' "${REPO}/scripts/$r"
        grep -q 'def shader_source' "${REPO}/scripts/$r"
    done
    ! grep -q 'LOOKS = {"nebula"' "${REPO}"/scripts/render-wallpapers.py "${REPO}"/scripts/render-theme-wallpapers.py
    # every brand pair the renderer writes is registered with GNOME and the Pulsar theme
    for n in nebula leak satin holo relief tide orbit beacon; do
        grep -q "pulsar-${n}-dark.jxl" "${REPO}/system_files/usr/share/gnome-background-properties/pulsar.xml"
        grep -q "pulsar-${n}-light.jxl" "${REPO}/system_files/usr/share/pulsar/themes/pulsar/theme.toml"
    done
}

@test "Silk's old names still reach Nebula" {
    # a render table written before the rename renders the same look
    grep -q 'ALIASES = {"silk": "nebula"}' "${REPO}/scripts/render-theme-wallpapers.py"
    # and every path an account may have saved stays a link in the image:
    # the brand .png names, Silk's pair, and silk-* in each theme's backgrounds/
    local step="${REPO}/build/pulsar-build/src/steps/theme.rs"
    grep -qF 'std::os::unix::fs::symlink(&name, &png)' "$step"
    grep -qF 'format!("{BRAND}/pulsar-silk-{v}.png")' "$step"
    grep -qF 'format!("{bg}/silk-{v}.jxl")' "$step"
    # nothing ships pointing at the old names
    ! grep -rq 'silk' "${REPO}/system_files/usr/share/glib-2.0/schemas" "${REPO}/system_files/usr/share/gnome-background-properties" "${REPO}/system_files/usr/share/pulsar/themes"
}

@test "follow-scheme rewrites only the GTK3 half after a Dark Style flip" {
    fake_dconf
    setkey /org/gnome/desktop/interface/color-scheme "'prefer-dark'"
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    grep -q '(dark)' "$XDG_CONFIG_HOME/gtk-3.0/gtk.css"
    # gtk-theme is only set where adw-gtk3 is installed (the image; not every build host)
    adw=; [ -d /usr/share/themes/adw-gtk3 ] && adw=1
    [ -z "$adw" ] || [ "$(key /org/gnome/desktop/interface/gtk-theme)" = "'adw-gtk3-dark'" ]
    gtk4_before=$(sha256sum "$XDG_CONFIG_HOME/gtk-4.0/gtk.css")
    setkey /org/gnome/desktop/interface/color-scheme "'default'"
    python3 "$ENGINE" follow-scheme >/dev/null
    grep -q '(light)' "$XDG_CONFIG_HOME/gtk-3.0/gtk.css"
    [ -z "$adw" ] || [ "$(key /org/gnome/desktop/interface/gtk-theme)" = "'adw-gtk3'" ]
    [ "$(sha256sum "$XDG_CONFIG_HOME/gtk-4.0/gtk.css")" = "$gtk4_before" ]
    # the scheme itself is the user's: follow-scheme never writes it back
    [ "$(key /org/gnome/desktop/interface/color-scheme)" = "'default'" ]
}

@test "btop gets a real theme for the scheme in effect, and follows a Dark Style flip" {
    # not the built-in TTY theme: it draws labels in ANSI white, pale on light
    fake_dconf
    setkey /org/gnome/desktop/interface/color-scheme "'prefer-dark'"
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    conf="$XDG_CONFIG_HOME/btop/btop.conf"
    file="$XDG_CONFIG_HOME/btop/themes/pulsar-pulsar.theme"
    grep -qx "color_theme = \"$file\"" "$conf"
    dark=$(grep '^theme\[main_fg\]' "$file")
    setkey /org/gnome/desktop/interface/color-scheme "'default'"
    python3 "$ENGINE" follow-scheme >/dev/null
    grep -qx "color_theme = \"$file\"" "$conf"
    light=$(grep '^theme\[main_fg\]' "$file")
    [ -n "$dark" ] && [ -n "$light" ] && [ "$dark" != "$light" ]
    ! grep -q '"TTY"' "$conf"
}

@test "follow-scheme re-sets the system accent on a flip, and only when it changes" {
    fake_dconf
    acc=/org/gnome/desktop/interface/accent-color
    setkey /org/gnome/desktop/interface/color-scheme "'prefer-dark'"
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    [ "$(key $acc)" = "'teal'" ]
    # Pulsar is teal on dark, blue on light
    setkey /org/gnome/desktop/interface/color-scheme "'default'"
    run python3 "$ENGINE" follow-scheme
    [ "$status" -eq 0 ]
    [[ "$output" == *"-> scheme"* ]]
    [ "$(key $acc)" = "'blue'" ]
    # already right: the key is not written again
    run python3 "$ENGINE" follow-scheme
    [ "$status" -eq 0 ]
    [[ "$output" != *"scheme"* ]]
    [ "$(key $acc)" = "'blue'" ]
    # a theme whose two variants share a name never writes it on a flip
    python3 "$ENGINE" set solarized --no-restart >/dev/null
    setkey /org/gnome/desktop/interface/color-scheme "'prefer-dark'"
    run python3 "$ENGINE" follow-scheme
    [ "$status" -eq 0 ]
    [[ "$output" != *"scheme"* ]]
    # an accent the user chose since is theirs, flip or no flip
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    setkey $acc "'pink'"
    setkey /org/gnome/desktop/interface/color-scheme "'default'"
    python3 "$ENGINE" follow-scheme >/dev/null
    [ "$(key $acc)" = "'pink'" ]
}

@test "follow-scheme does nothing with no theme applied, or a single-mode one" {
    fake_dconf
    python3 "$ENGINE" follow-scheme
    [ ! -e "$XDG_CONFIG_HOME/gtk-3.0/gtk.css" ]
    python3 "$ENGINE" set dracula --no-restart >/dev/null
    before=$(sha256sum "$XDG_CONFIG_HOME/gtk-3.0/gtk.css")
    setkey /org/gnome/desktop/interface/color-scheme "'default'"
    python3 "$ENGINE" follow-scheme
    [ "$(sha256sum "$XDG_CONFIG_HOME/gtk-3.0/gtk.css")" = "$before" ]
}

# --- agents: coding agents draw with the terminal's colors ---------------

agent_homes() {
    printf '{\n  "numStartups": 3,\n  "projects": {}\n}\n' > "$HOME/.claude.json"
    mkdir -p "$HOME/.claude" "$HOME/.gemini" "$XDG_CONFIG_HOME/opencode"
    printf '{\n  "model": "opus"\n}\n' > "$HOME/.claude/settings.json"
    printf '{}\n' > "$HOME/.gemini/settings.json"
}
jkey() { python3 -c 'import json,sys; d=json.load(open(sys.argv[1]))
for p in sys.argv[2].split("."): d = d.get(p) if isinstance(d, dict) else None
print("" if d is None else d)' "$1" "$2"; }

@test "agents: each installed agent is set to the terminal's colors, and nothing else of its config moves" {
    fake_dconf
    setkey /org/gnome/desktop/interface/color-scheme "'prefer-dark'"
    agent_homes
    before=$(cat "$HOME/.claude.json")
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    # settings.json, where Claude Code's /config has kept it since 2.1.119
    [ "$(jkey "$HOME/.claude/settings.json" theme)" = dark-ansi ]
    [ "$(jkey "$HOME/.claude/settings.json" model)" = opus ]
    [ "$(cat "$HOME/.claude.json")" = "$before" ]
    [ "$(jkey "$HOME/.gemini/settings.json" ui.theme)" = ANSI ]
    [ "$(jkey "$XDG_CONFIG_HOME/opencode/tui.json" theme)" = system ]
}

@test "agents: opencode 2's cli.json gets the theme where it exists, and tui.json is left to 1.x" {
    fake_dconf
    setkey /org/gnome/desktop/interface/color-scheme "'prefer-dark'"
    mkdir -p "$XDG_CONFIG_HOME/opencode"
    printf '{"theme": {"mode": "system"}, "keybinds": {}}\n' > "$XDG_CONFIG_HOME/opencode/cli.json"
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    [ "$(jkey "$XDG_CONFIG_HOME/opencode/cli.json" theme.name)" = system ]
    [ "$(jkey "$XDG_CONFIG_HOME/opencode/cli.json" theme.mode)" = system ]
    [ ! -e "$XDG_CONFIG_HOME/opencode/tui.json" ]
}

@test "agents: agy's ~/.gemini alone gets no Gemini CLI settings file" {
    fake_dconf
    setkey /org/gnome/desktop/interface/color-scheme "'prefer-dark'"
    mkdir -p "$HOME/.gemini/config" "$HOME/.gemini/antigravity-cli"
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    [ ! -e "$HOME/.gemini/settings.json" ]
}

@test "agents: light avoids the ANSI themes that draw text in color 7" {
    fake_dconf
    setkey /org/gnome/desktop/interface/color-scheme "'default'"
    agent_homes
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    [ "$(jkey "$HOME/.claude/settings.json" theme)" = light ]
    [ "$(jkey "$HOME/.gemini/settings.json" ui.theme)" = "Default Light" ]
}

@test "agents: a Dark Style flip redoes them, like GTK3" {
    fake_dconf
    setkey /org/gnome/desktop/interface/color-scheme "'prefer-dark'"
    agent_homes
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    setkey /org/gnome/desktop/interface/color-scheme "'default'"
    python3 "$ENGINE" follow-scheme >/dev/null
    [ "$(jkey "$HOME/.claude/settings.json" theme)" = light ]
}

@test "agents: none installed means no agent config is created" {
    fake_dconf
    run python3 "$ENGINE" set pulsar --no-restart
    [ "$status" -eq 0 ]
    [ ! -e "$HOME/.claude.json" ]
    [ ! -e "$HOME/.claude" ]
    [ ! -e "$HOME/.gemini" ]
    [ ! -e "$XDG_CONFIG_HOME/opencode/tui.json" ]
}

@test "agents: revert takes back only the theme key, keeps a later choice, and removes files it made" {
    fake_dconf
    setkey /org/gnome/desktop/interface/color-scheme "'prefer-dark'"
    agent_homes
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    # the user picks their own theme in opencode afterwards
    printf '{"theme": "tokyonight"}\n' > "$XDG_CONFIG_HOME/opencode/tui.json"
    python3 "$ENGINE" revert --to image >/dev/null
    [ -z "$(jkey "$HOME/.claude/settings.json" theme)" ]
    [ "$(jkey "$HOME/.claude/settings.json" model)" = opus ]
    [ -z "$(jkey "$HOME/.gemini/settings.json" ui.theme)" ]
    [ "$(jkey "$XDG_CONFIG_HOME/opencode/tui.json" theme)" = tokyonight ]
}

@test "agents: a config that is not JSON, or holds the key as a non-object, is left alone" {
    fake_dconf
    printf '{}\n' > "$HOME/.claude.json"
    mkdir -p "$HOME/.claude" "$XDG_CONFIG_HOME/opencode"
    printf 'not json {' > "$HOME/.claude/settings.json"
    printf '{"theme": "tokyonight"}\n' > "$XDG_CONFIG_HOME/opencode/cli.json"
    run python3 "$ENGINE" set pulsar --no-restart
    [ "$status" -eq 0 ]
    [ "$(cat "$HOME/.claude/settings.json")" = "not json {" ]
    [ "$(jkey "$XDG_CONFIG_HOME/opencode/cli.json" theme)" = tokyonight ]
}

# --- the user's own choices, and runs nobody asked for -------------------

@test "follow-scheme leaves a btop theme and an agent theme chosen since alone" {
    fake_dconf
    setkey /org/gnome/desktop/interface/color-scheme "'prefer-dark'"
    agent_homes
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    conf="$XDG_CONFIG_HOME/btop/btop.conf"
    sed -i 's|^color_theme = .*|color_theme = "gruvbox_dark"|' "$conf"
    python3 -c 'import json,sys; p=sys.argv[1]; d=json.load(open(p)); d["theme"]="dark-daltonized"; json.dump(d, open(p, "w"))' "$HOME/.claude/settings.json"
    setkey /org/gnome/desktop/interface/color-scheme "'default'"
    python3 "$ENGINE" follow-scheme >/dev/null
    grep -qx 'color_theme = "gruvbox_dark"' "$conf"
    [ "$(jkey "$HOME/.claude/settings.json" theme)" = dark-daltonized ]
    # the one the user did not touch still follows the flip
    [ "$(jkey "$HOME/.gemini/settings.json" ui.theme)" = "Default Light" ]
    grep -q '(light)' "$XDG_CONFIG_HOME/gtk-3.0/gtk.css"
    # and a full set is the user asking: it does overwrite
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    [ "$(jkey "$HOME/.claude/settings.json" theme)" = light ]
}

@test "first login keeps an agent theme the user chose before, and an editor scheme counts as their own look" {
    fake_dconf
    setkey /org/gnome/desktop/interface/color-scheme "'prefer-dark'"
    printf '{}\n' > "$HOME/.claude.json"
    mkdir -p "$HOME/.claude"
    printf '{"theme": "dark-daltonized"}\n' > "$HOME/.claude/settings.json"
    python3 "$ENGINE" init >/dev/null
    grep -q '"applied"' "$XDG_STATE_HOME/pulsar-theme/init.json"
    [ "$(jkey "$HOME/.claude/settings.json" theme)" = dark-daltonized ]
    rm -rf "$XDG_STATE_HOME/pulsar-theme"
    fake_dconf
    setkey /org/gnome/TextEditor/style-scheme "'classic'"
    python3 "$ENGINE" init >/dev/null
    grep -q '"skipped"' "$XDG_STATE_HOME/pulsar-theme/init.json"
    grep -q 'editor color scheme' "$XDG_STATE_HOME/pulsar-theme/init.json"
}

@test "revert keeps extensions enabled since theming, and a list the engine never wrote" {
    fake_dconf
    setkey /org/gnome/shell/enabled-extensions "['mine@user']"
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    [[ "$(key /org/gnome/shell/enabled-extensions)" == *pulsar-theme@arclight.digital* ]]
    setkey /org/gnome/shell/enabled-extensions "['mine@user', 'pulsar-theme@arclight.digital', 'new@user']"
    python3 "$ENGINE" revert --to image >/dev/null
    [ "$(key /org/gnome/shell/enabled-extensions)" = "['mine@user', 'new@user']" ]
    # already on before theming: the engine never wrote the list, revert never touches it
    fake_dconf
    rm -rf "$XDG_STATE_HOME/pulsar-theme"
    setkey /org/gnome/shell/enabled-extensions "['pulsar-theme@arclight.digital', 'x@user']"
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    python3 "$ENGINE" revert --to image >/dev/null
    [ "$(key /org/gnome/shell/enabled-extensions)" = "['pulsar-theme@arclight.digital', 'x@user']" ]
}

@test "render touches nothing under the real home, agent configs and the Flatpak editor included" {
    printf '{"theme": "light-daltonized"}\n' > "$HOME/.claude.json"
    mkdir -p "$HOME/.gemini" "$HOME/.var/app/org.gnome.TextEditor" "$XDG_CONFIG_HOME/opencode"
    before=$(cd "$HOME" && find . -printf '%p %s\n' | sort | sha256sum)
    run python3 "$ENGINE" render dracula "${BATS_TEST_TMPDIR}/out"
    [ "$status" -eq 0 ]
    [ "$(cd "$HOME" && find . -printf '%p %s\n' | sort | sha256sum)" = "$before" ]
    [ "$(cat "$HOME/.claude.json")" = '{"theme": "light-daltonized"}' ]
    [ -s "${BATS_TEST_TMPDIR}/out/.config/gtk-4.0/gtk.css" ]
}

@test "a lone surrogate in an agent's JSON survives set, still escaped, and the rest stays UTF-8" {
    fake_dconf
    setkey /org/gnome/desktop/interface/color-scheme "'prefer-dark'"
    printf '{}\n' > "$HOME/.claude.json"
    mkdir -p "$HOME/.claude"
    printf '{"history": [{"display": "x \\ud83d"}], "e": "\xc3\xa9"}\n' > "$HOME/.claude/settings.json"
    run python3 "$ENGINE" set pulsar --no-restart
    [ "$status" -eq 0 ]
    grep -qF '"display": "x \ud83d"' "$HOME/.claude/settings.json"
    grep -q '"e": "é"' "$HOME/.claude/settings.json"
    [ "$(jkey "$HOME/.claude/settings.json" theme)" = dark-ansi ]
}

@test "a dotfile symlinked inside home is written through and stays a link, with its mode" {
    fake_dconf
    mkdir -p "$HOME/dots" "$XDG_CONFIG_HOME/gtk-4.0" "$XDG_CONFIG_HOME/btop"
    echo '/* mine */' > "$HOME/dots/gtk.css"
    chmod 644 "$HOME/dots/gtk.css"
    ln -s ../../dots/gtk.css "$XDG_CONFIG_HOME/gtk-4.0/gtk.css"
    printf 'update_ms = 1500\n' > "$XDG_CONFIG_HOME/btop/btop.conf"
    chmod 640 "$XDG_CONFIG_HOME/btop/btop.conf"
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    [ -L "$XDG_CONFIG_HOME/gtk-4.0/gtk.css" ]
    grep -q 'pulsar-theme (managed' "$HOME/dots/gtk.css"
    [ "$(stat -c %a "$HOME/dots/gtk.css")" = 644 ]
    [ "$(stat -c %a "$XDG_CONFIG_HOME/btop/btop.conf")" = 640 ]
    python3 "$ENGINE" revert --to image >/dev/null
    [ -L "$XDG_CONFIG_HOME/gtk-4.0/gtk.css" ]
    [ "$(cat "$HOME/dots/gtk.css")" = '/* mine */' ]
}

@test "a dotfile symlinked out of home is neither written through nor replaced" {
    fake_dconf
    mkdir -p "${BATS_TEST_TMPDIR}/store" "$XDG_CONFIG_HOME/gtk-4.0"
    echo '/* managed elsewhere */' > "${BATS_TEST_TMPDIR}/store/gtk.css"
    ln -s "${BATS_TEST_TMPDIR}/store/gtk.css" "$XDG_CONFIG_HOME/gtk-4.0/gtk.css"
    run python3 "$ENGINE" set pulsar --no-restart
    [ "$status" -eq 0 ]
    [[ "$output" == *"links outside your home folder"* ]]
    [ -L "$XDG_CONFIG_HOME/gtk-4.0/gtk.css" ]
    [ "$(cat "${BATS_TEST_TMPDIR}/store/gtk.css")" = '/* managed elsewhere */' ]
    # the rest of the theme still lands
    grep -q 'pulsar-theme (managed' "$XDG_CONFIG_HOME/gtk-3.0/gtk.css"
}

@test "glass windows: GTK paints no window ground, the Shell's glass is the window's color" {
    fake_dconf
    setkey /org/gnome/shell/extensions/pulsar-theme/glass true
    setkey /org/gnome/shell/extensions/pulsar-theme/window-glass true
    setkey /org/gnome/shell/enabled-extensions "['pulsar-theme@arclight.digital']"
    # clear at any tint: the extension draws the ground on the theme's palette
    for tint in 0.0 0.5 1.0; do
        setkey /org/gnome/shell/extensions/pulsar-theme/glass-tint "$tint"
        python3 "$ENGINE" set pulsar --no-restart >/dev/null
        grep -q -- '--window-bg-color: alpha(#[0-9a-f]*, 0.8);' "$XDG_CONFIG_HOME/gtk-4.0/gtk.css"
        # the tint is the glass shader's color strength (glass.js setTint),
        # live in the Shell: nothing the engine writes follows it
        cat "$XDG_CONFIG_HOME/gtk-4.0/gtk.css" "$XDG_STATE_HOME"/pulsar-theme/shell/gnome-shell-*.css \
            > "${BATS_TEST_TMPDIR}/written-$tint"
    done
    cmp "${BATS_TEST_TMPDIR}/written-0.0" "${BATS_TEST_TMPDIR}/written-1.0"
    cmp "${BATS_TEST_TMPDIR}/written-0.0" "${BATS_TEST_TMPDIR}/written-0.5"
    # the Shell's sheet carries GTK's grounds for that glass, the popover's
    # at the alpha GTK paints its body
    for mode in dark light; do
        sheet="$XDG_STATE_HOME/pulsar-theme/shell/gnome-shell-$mode.css"
        grep -A3 '^\.pulsar-glass-colors {$' "$sheet" | grep -q -- '-pulsar-window: #[0-9a-f]\{6\};'
        grep -A3 '^\.pulsar-glass-colors {$' "$sheet" | grep -q -- '-pulsar-popover: rgba([0-9, ]*, 0\.5);'
        # the bar's color is the glass's too: St paints none
        grep -q -- '^\.pulsar-glass #panel { background-color: transparent; -pulsar-glass-tint: rgba(' "$sheet"
    done
}

# Stock-grey leaks: a state stock styles with its own grey (`.button:active:hover`)
# on a control the Shell sheet names beats the sheet's shorter rule and shows
# as a grey slab. tests/theme-gate/stock_states.py reads this machine's stock
# sheet; a build host without GNOME Shell has nothing to compare against.
@test "no stock state keeps stock's grey on a control the Shell sheet names" {
    run python3 "${REPO}/tests/theme-gate/stock_states.py" check
    [ "$status" -ne 77 ] || skip "no gnome-shell-theme.gresource here"
    [ "$status" -eq 0 ] || { echo "$output"; false; }
}

@test "the generated stock-states block is what the script writes today" {
    run python3 "${REPO}/tests/theme-gate/stock_states.py" emit
    [ "$status" -ne 77 ] || skip "no gnome-shell-theme.gresource here"
    [ "$status" -eq 0 ]
    tpl="${REPO}/system_files/usr/share/pulsar/theme/templates/gnome-shell.css"
    got=$(sed -n '/^\/\* BEGIN stock states/,/^\/\* END stock states \*\//p' "$tpl")
    [ "$got" = "$output" ] || { diff <(echo "$output") <(echo "$got"); false; }
}

@test "glow: the Shell's rules are always written under .pulsar-glow, GTK's only while the switch is on" {
    fake_dconf
    setkey /org/gnome/shell/enabled-extensions "['pulsar-theme@arclight.digital']"
    setkey /org/gnome/shell/extensions/pulsar-theme/glow true
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    grep -q -- 'check:indeterminate:not(:disabled)' "$XDG_CONFIG_HOME/gtk-4.0/gtk.css"
    grep -q -- 'treeview check:checked:not(:disabled)' "$XDG_CONFIG_HOME/gtk-3.0/gtk.css"
    grep -q '^\.pulsar-glow \.slider { -pulsar-glow: rgba(' "$XDG_STATE_HOME/pulsar-theme/shell/gnome-shell-dark.css"
    # off: GTK loses its block; the Shell keeps its rules, which the extension
    # switches with the class
    setkey /org/gnome/shell/extensions/pulsar-theme/glow false
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    ! grep -q -- 'check:indeterminate:not(:disabled)' "$XDG_CONFIG_HOME/gtk-4.0/gtk.css"
    ! grep -q -- 'treeview check:checked:not(:disabled)' "$XDG_CONFIG_HOME/gtk-3.0/gtk.css"
    grep -q '\.pulsar-glow \.quick-toggle:checked' "$XDG_STATE_HOME/pulsar-theme/shell/gnome-shell-dark.css"
    # high contrast wins over the switch
    setkey /org/gnome/shell/extensions/pulsar-theme/glow true
    setkey /org/gnome/desktop/a11y/interface/high-contrast true
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    ! grep -q -- 'check:indeterminate:not(:disabled)' "$XDG_CONFIG_HOME/gtk-4.0/gtk.css"
}

# The generated block must open the sheet: at equal specificity the later
# rule wins, and a generated `.button:checked` after `.quick-toggle:checked`
# turned every checked quick toggle grey (1a704c7). Every hand-written rule
# comes after it, so the theme's own rules win every tie.
@test "the generated stock-states block opens the Shell sheet" {
    tpl="${REPO}/system_files/usr/share/pulsar/theme/templates/gnome-shell.css"
    begin=$(grep -n '^/\* BEGIN stock states' "$tpl" | cut -d: -f1)
    first=$(grep -n '{' "$tpl" | head -1 | cut -d: -f1)
    [ -n "$begin" ]
    [ "$begin" -lt "$first" ]
}

@test "an image update's new templates reach a theme set before it, once, at the next login" {
    fake_dconf
    setkey /org/gnome/shell/enabled-extensions "['pulsar-theme@arclight.digital']"
    tpl="${BATS_TEST_TMPDIR}/templates"
    cp -r "$PULSAR_THEME_TEMPLATES" "$tpl"
    export PULSAR_THEME_TEMPLATES="$tpl"
    sheet="$XDG_STATE_HOME/pulsar-theme/shell/gnome-shell-dark.css"
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    ! grep -q 'pulsar-new-surface' "$sheet"
    # nothing changed: the extension's check at login redoes nothing
    before=$(stat -c %Y.%i "$sheet")
    python3 "$ENGINE" window-glass --if-stale >/dev/null
    [ "$(stat -c %Y.%i "$sheet")" = "$before" ]
    # the next image learns a surface
    echo '.pulsar-new-surface { -pulsar-light: {{accent}}; }' >> "$tpl/gnome-shell.css"
    python3 "$ENGINE" window-glass --if-stale >/dev/null
    grep -q '^\.pulsar-new-surface { -pulsar-light: #' "$sheet"
    # and only once
    before=$(stat -c %Y.%i "$sheet")
    python3 "$ENGINE" window-glass --if-stale >/dev/null
    [ "$(stat -c %Y.%i "$sheet")" = "$before" ]
}

# Glass windows reach menus, popovers and dialogs. Popovers and floating
# dialogs are windows of their own (the extension blurs behind them); a
# dialog or a toast inside its window can only be blurred by GTK itself, so
# it is solid unless GTK is new enough to (the reduced-motion gate).
@test "glass: popovers and floating dialogs go translucent, in-window sheets and toasts solid then gated glass" {
    fake_dconf
    setkey /org/gnome/shell/extensions/pulsar-theme/glass true
    setkey /org/gnome/shell/extensions/pulsar-theme/window-glass true
    setkey /org/gnome/shell/enabled-extensions "['pulsar-theme@arclight.digital']"
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    css="$XDG_CONFIG_HOME/gtk-4.0/gtk.css"
    # a popover's body at POPUP_GROUND, which the Shell finds its shape by
    # and takes back out of the glass
    grep -q -- '--popover-bg-color: alpha(#[0-9a-f]*, 0.5);' "$css"
    # a floating dialog and a view: no ground of their own, the glass is it
    # (a dialog's in the popover's color: glass.js WindowGlass)
    grep -q -- '--dialog-bg-color: alpha(#[0-9a-f]*, 0.8);' "$css"
    grep -q -- '--view-bg-color: alpha(#[0-9a-f]*, 0);' "$css"
    # GNOME's structure in glass (Nick 2026-11-10): sidebar and main area
    # both paint nothing over the window's 80%, as a one-pane app's body
    grep -q -- '^  --sidebar-bg-color: alpha(#e9ecf6, 0);$' "$css"  # Pulsar light's sidebar
    ! grep -q '^\.content-pane {$' "$css" || false
    ! grep -q 'content-pane .*{$' "$css" || false
    # a .view window (Files) paints the view's ground, none under glass: its
    # sidebar sat on bare glass, so the window gets the same 80% as any other
    grep -A1 '^window\.view:not(\.fullscreen) {$' "$css" | grep -q '^  background-color: alpha(#f1f3fa, 0\.8);$'  # Pulsar light's background
    # so Text Editor's page needs no rule of its own
    ! grep -q 'org-gnome-TextEditor' "$css" || false
    # what stock draws as a bar of its own is solid: a raised top bar, a
    # plain header bar, tab, search and action bars, in the header color;
    # a flat top bar is part of its pane, so nothing paints it
    grep -q -- '^  --headerbar-bg-color: #e6e9f5;$' "$css"        # Pulsar light's headerbar
    grep -q -- '^  --headerbar-backdrop-color: #f1f3fa;$' "$css"  # and its window
    ! grep -q 'toolbarview > \.top-bar' "$css" || false
    # every GTK: the in-window sheet solid, in the popover's color, inside each variant's block
    grep -A1 '^dialog-host > dialog floating-sheet > sheet, dialog-host > dialog bottom-sheet > sheet {$' "$css" |
        grep -q '^  background-color: #ffffff;$'   # Pulsar light's popover
    grep -q '^toast { background-color: #[0-9a-f]*; color: #[0-9a-f]*; }$' "$css"
    # fullscreen has no blur behind it: its grounds solid
    grep -A1 '^window.fullscreen {$' "$css" | grep -q -- '^  --window-bg-color: #[0-9a-f]*;$'
    # what sits over a page or inside a control is solid, in the theme's own
    # colors, so stock paints it as GNOME does (Files' floating bar showed
    # the list through it)
    local fl='^\.floating-bar, \.overlay-pane, switch > slider, scale > trough > slider, magnifier, editablelabel > stack > text, treeview entry {$'
    grep -A3 "$fl" "$css" | grep -q -- '^  --view-bg-color: #ffffff;$'      # Pulsar light's view, solid
    grep -A3 "$fl" "$css" | grep -q -- '^  --window-bg-color: #f1f3fa;$'    # and its window
    grep -A7 "$fl" "$css" | grep -q -- '^  --sidebar-bg-color: #e9ecf6;$'   # and its sidebar
    grep -A1 '^\.floating-bar, \.floating-bar:backdrop {$' "$css" | grep -q '^  background-color: #ffffff;$'
    # GTK 4.22: glass, in top-level blocks only a GTK that knows reduced motion keeps
    [ "$(grep -c '^@media (prefers-color-scheme: \(light\|dark\)) and (prefers-reduced-motion: no-preference), (prefers-color-scheme: \(light\|dark\)) and (prefers-reduced-motion: reduce) {$' "$css")" -eq 2 ]
    # each the palette glass of the popover's color in its scheme, painting the whole sheet
    [ "$(grep -c 'backdrop-filter: blur(12px) url("pulsar-backdrop.svg#\(light\|dark\)-popover");' "$css")" -eq 6 ]
    [ "$(grep -B1 'backdrop-filter: blur(12px)' "$css" | grep -c '^  background-color: transparent;$')" -eq 6 ]
    # the gated blocks come last, so they win over the solid ones
    last_solid=$(grep -n '^toast { background-color' "$css" | tail -1 | cut -d: -f1)
    first_gate=$(grep -n 'prefers-reduced-motion' "$css" | head -1 | cut -d: -f1)
    [ "$last_solid" -lt "$first_gate" ]
    # and the filters they name sit beside gtk.css, one per scheme
    svg="$XDG_CONFIG_HOME/gtk-4.0/pulsar-backdrop.svg"
    for f in light-popover dark-popover; do grep -q "<filter id=\"$f\"" "$svg"; done
    run python3 "${REPO}/tests/fixtures/sheet-filter-check.py" "$svg" "$css"
    [ "$status" -eq 0 ] || { echo "$output"; false; }
}

@test "glass off: popovers and dialogs opaque, toasts still themed, no sheet glass" {
    fake_dconf
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    css="$XDG_CONFIG_HOME/gtk-4.0/gtk.css"
    grep -q -- '--popover-bg-color: #[0-9a-f]*;' "$css"
    grep -q -- '--dialog-bg-color: #[0-9a-f]*;' "$css"
    grep -q '^toast { background-color: #[0-9a-f]*; color: #[0-9a-f]*; }$' "$css"
    ! grep -q 'dialog-host\|backdrop-filter\|prefers-reduced-motion' "$css"
    [ ! -e "$XDG_CONFIG_HOME/gtk-4.0/pulsar-backdrop.svg" ]
}

@test "glass: the filter the Glass windows switch writes is revert's to take back" {
    fake_dconf
    setkey /org/gnome/shell/enabled-extensions "['pulsar-theme@arclight.digital']"
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    [ ! -e "$XDG_CONFIG_HOME/gtk-4.0/pulsar-backdrop.svg" ]
    setkey /org/gnome/shell/extensions/pulsar-theme/glass true
    setkey /org/gnome/shell/extensions/pulsar-theme/window-glass true
    python3 "$ENGINE" window-glass >/dev/null
    [ -e "$XDG_CONFIG_HOME/gtk-4.0/pulsar-backdrop.svg" ]
    python3 "$ENGINE" revert --to image >/dev/null
    [ ! -e "$XDG_CONFIG_HOME/gtk-4.0/pulsar-backdrop.svg" ]
}

# GTK's own parser on the rendered gtk.css: no errors, and the gated glass
# kept by a GTK that has backdrop-filter. Skipped without GTK 4 bindings.
@test "glass: GTK parses the rendered gtk.css cleanly" {
    python3 -c 'import gi; gi.require_version("Gtk", "4.0"); from gi.repository import Gtk' 2>/dev/null ||
        skip "no GTK 4 bindings here"
    # GTK's CSS parser segfaults with no display, and every crash reaches the
    # host's crash records and the user's notices, even from a container.
    # root-check runs this file under a headless mutter, which sets one.
    [ -n "${WAYLAND_DISPLAY:-}${DISPLAY:-}" ] || skip "no display: GTK's CSS parser crashes without one"
    fake_dconf
    setkey /org/gnome/shell/extensions/pulsar-theme/glass true
    setkey /org/gnome/shell/extensions/pulsar-theme/window-glass true
    setkey /org/gnome/shell/enabled-extensions "['pulsar-theme@arclight.digital']"
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    run python3 "${REPO}/tests/fixtures/gtk-css-parse.py" "$XDG_CONFIG_HOME/gtk-4.0/gtk.css"
    [ "$status" -eq 0 ]
    [[ "$output" == *"errors: []"* ]]
    # a GTK that has backdrop-filter keeps it; an older one drops the block
    [[ "$output" == *"gated: True True"* || "$output" == *"gated: False False"* ]]
}

# The theme gate's own judgments, without a Shell: tests/theme-gate/scenario.py
# imported for its pure functions.
gate_py() {
    GATE_OUT="${BATS_TEST_TMPDIR}/out" GATE_APPS_LOG="${BATS_TEST_TMPDIR}/apps.log" \
        GATE_SHELL_LOG="${BATS_TEST_TMPDIR}/shell.log" \
        python3 -c "import sys; sys.path.insert(0, '${REPO}/tests/theme-gate'); import scenario as s; $1"
}

@test "theme gate: a pulsar-theme warning or a JS error in the Shell log fails it" {
    printf '%s\n' '(gnome-shell:49): libmutter-WARNING **: There is no colord server available' > "${BATS_TEST_TMPDIR}/shell.log"
    run gate_py 'print(s.shell_log_problems("t"))'
    [ "$output" = "[]" ]
    printf '%s\n' '(gnome-shell:49): GNOME Shell-WARNING **: 23:31:09.539: pulsar-theme: glass: menu: boom' \
        'JS ERROR: TypeError: x is undefined' >> "${BATS_TEST_TMPDIR}/shell.log"
    run gate_py 'print(len(s.shell_log_problems("t")))'
    [ "$output" = "2" ]
    # and the log is kept beside the report
    [ -s "${BATS_TEST_TMPDIR}/out/t-shell.log" ]
}

@test "theme gate: glass off its host, missing or hidden fails the glass scenario" {
    run gate_py '
import copy
host = [100, 100, 200, 80]
good = {"name": "m", "kind": "surface", "host": host, "shown": True, "opacity": 255, "box": [100, 106, 200, 74],
        "under": {"rect": host, "visible": True, "mapped": True, "opacity": 255, "parent": True, "beside": True},
        "over": {"rect": host, "visible": True, "mapped": True, "opacity": 255, "parent": True, "beside": True},
        "blur": {"rect": [36, 42, 328, 202], "visible": True, "mapped": True},
        "light": {"rect": [52, 58, 296, 170], "visible": True, "mapped": True}}
def bad(fn):
    r = copy.deepcopy(good); fn(r); return bool(s.glass_faults(r))
print(s.glass_faults(good) == [],
      bad(lambda r: r["under"].update(rect=[103, 100, 200, 80])),
      bad(lambda r: r["over"].update(beside=False)),
      bad(lambda r: r["blur"].update(visible=False)),
      bad(lambda r: r["light"].update(rect=[62, 58, 296, 170])),
      bad(lambda r: r.update(under=None)),
      bad(lambda r: r.update(host=[None, 100, 200, 80])),
      bad(lambda r: r.update(error="no glass surface for it")))
win = {"name": "w", "kind": "window", "frame": [60, 80, 1000, 700], "shown": True,
       "blur": {"rect": [12, 32, 1096, 796], "visible": True, "mapped": True, "inWindow": True}}
print(s.glass_faults(win) == [], bool(s.glass_faults(dict(win, blur=dict(win["blur"], rect=[22, 32, 1096, 796])))))'
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    [ "${lines[0]}" = "True True True True True True True True" ]
    [ "${lines[1]}" = "True True" ]
}

# bats test_tags=node
@test "theme gate: leaks --contrast judges text over the grounds beneath it, and not text on glass" {
    run gate_py '
run = {"m: menu|": ["255,255,255,255", None, None, None],
       "m: menu > box[0]|": ["0,0,0,20", None, None, None],
       "m: menu > box[0] > label[0]|": [None, "119,119,119,255", None, None],
       "m: menu > box[0] > label[1]|": [None, "0,0,0,255", None, None],
       "g: glass|": ["30,30,30,128", None, None, None],
       "g: glass > label[0]|": [None, "255,255,255,255", None, None]}
bad, judged, unjudged = s.low_contrast(run)
print([b["path"] for b in bad], judged, unjudged)'
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    [ "$output" = "['menu > box[0] > label[0]'] 2 1" ]
}

# glass.js and extension.js themselves, under node: tests/fixtures/shell-js.mjs
# fakes their gi:// and resource:// imports, and nothing else of them.
need_node() {
    command -v node >/dev/null || skip "no node here"
}

shell_js() {
    EXT="${REPO}/system_files/usr/share/gnome-shell/extensions/pulsar-theme@arclight.digital" \
        HARNESS="${REPO}/tests/fixtures/shell-js.mjs" node --input-type=module -
}

# bats test_tags=node
@test "glass: one bad frame's NaN size never takes the half-float targets away" {
    need_node
    run shell_js <<'JS'
const {load, fake, provide, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
// Cogl as GJS hands it a size: NaN arrives as 0, a texture of no size is
// null ("cogl_texture_2d_new_with_format: assertion 'width >= 1' failed"),
// and an offscreen on null throws
const cogl = {halfFails: false, allFail: false, asked: 0};
const tex = (W, H, fmt) => {
    cogl.asked++;
    const [w, h] = [W, H].map(v => (Number.isNaN(v) ? 0 : v));
    if (w < 1 || h < 1)
        return null;
    if (cogl.allFail || (fmt === 'half' && cogl.halfFails))
        throw new Error(`no ${fmt} texture`);
    return {w, h, fmt};
};
provide('Cogl', fake('Cogl', {
    PixelFormat: {RGBA_FP_16161616_PRE: 'half'},
    Texture2D: {new_with_format: (_c, W, H, f) => tex(W, H, f), new_with_size: (_c, W, H) => tex(W, H, '8-bit')},
    Offscreen: {new_with_texture: t => {
        if (!t)
            throw new Error('Expected type Cogl.Texture, got null');
        return fake('fb');
    }},
}));
globalThis.stage = Object.assign(new Signals(), {context: fake('context')});
const g = await load(`${process.env.EXT}/glass.js`, ['makeTarget', 'matrixRect', 'deviceRect', 'Views']);
const half = () => g.__peek('floatTargets');

// a size no texture can have is refused before Cogl is asked (and logs its
// assertion), and says nothing about the driver
assert.throws(() => g.makeTarget(NaN, NaN));
assert.throws(() => g.makeTarget(0, 64));
assert.equal(cogl.asked, 0);
assert.equal(half(), true);
assert.equal(g.makeTarget(64, 32).tex.fmt, 'half');
assert.equal(g.makeTarget(64, 32, false).tex.fmt, '8-bit');
// nor does a size 8-bit fails at too
cogl.allFail = true;
assert.throws(() => g.makeTarget(64, 64));
assert.equal(half(), true);
cogl.allFail = false;

// a NaN never makes a rect: through the matrices (an offscreen, a clone)...
const ident = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
const fb = fake('fb', {
    get_modelview_matrix: () => ({multiply: () => ({to_float: () => ident})}),
    get_viewport4fv: () => [0, 0, 200, 100],
});
const out = {};
assert.equal(g.matrixRect(fb, -0.5, -0.5, 1, 1, out), true);
assert.deepEqual([out.x, out.y, out.w, out.h], [50, 25, 100, 50]);
assert.equal(g.matrixRect(fb, NaN, 0, 1, 1, out), false);
assert.equal(g.matrixRect(fb, 0, 0, Infinity, 1, out), false);
// ...or from its place on a stage view
g.Views.watch();
stage.emit('before-paint', {get_framebuffer: () => fb, layout: {x: 0, y: 0, width: 200, height: 100},
    get_scale: () => 1});
const actor = pos => ({get_transformed_position: () => pos, get_transformed_size: () => [50, 50],
    width: 50, height: 50});
assert.equal(g.deviceRect(fb, actor([10, 20]), 0, 0, 50, 50, out), true);
assert.deepEqual([out.x, out.y, out.w, out.h], [10, 20, 50, 50]);
assert.equal(g.deviceRect(fb, actor([NaN, 20]), 0, 0, 50, 50, out), false);

// a half-float target that fails where 8-bit works: no half floats here
cogl.halfFails = true;
assert.equal(g.makeTarget(64, 32).tex.fmt, '8-bit');
assert.equal(half(), false);
console.log('ok');
JS
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    [ "${lines[-1]}" = ok ]
}

# bats test_tags=node
@test "glass: the command menu always has a ground, made once, and gone with the glass" {
    need_node
    run shell_js <<'JS'
const {load, fake, provide, FakeActor, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
const settings = {'glass': true, 'window-glass': true, 'lighting': false, 'glow': false, 'focus-brackets': false,
    'glass-off-power-saver': true, 'glass-off-gaming': false};
const a11y = {'high-contrast': false};
const keys = vals => Object.assign(new Signals(), {get_boolean: k => !!vals[k], get_double: () => 0.5});
provide('main', fake('main', {
    sessionMode: Object.assign(new Signals(), {isLocked: false, isGreeter: false, currentMode: 'user'}),
    layoutManager: Object.assign(new Signals(), {uiGroup: new FakeActor(), panelBox: new Signals()}),
}));
const {Glass} = await load(`${process.env.EXT}/glass.js`);
// a Glass as its constructor leaves one, without what it hooks into the Shell
const glass = Object.assign(Object.create(Glass.prototype), {
    _settings: keys(settings), _a11y: keys(a11y),
    _surfaces: new Map(), _windows: new Map(), _glassy: new WeakSet(),
});

// the menu's window: its frame inside a buffer with room for its shadow,
// the window's own surfaces already in its actor
const group = new FakeActor();
// the Shell's `global`, which is node's globalThis
Object.assign(globalThis, {get_window_actors: () => group.get_children(), display: fake('display'),
    workspace_manager: fake('workspace_manager'), stage: fake('stage'), compositor: fake('compositor')});
const menu = () => {
    const win = Object.assign(new Signals(), {
        get_frame_rect: () => ({x: 124, y: 80, width: 620, height: 520}),
        get_buffer_rect: () => ({x: 100, y: 56, width: 668, height: 568}),
        get_gtk_application_id: () => 'digital.arclight.Pulsar.Menu',
    });
    const actor = new FakeActor({meta_window: win});
    actor.add_child(new FakeActor({name: 'surfaces'}));
    group.add_child(actor);
    return actor;
};
const actor = menu(), win = actor.meta_window;
const grounds = () => actor.get_children().filter(c => c.has_style_class_name('popup-menu-content'));
const ground = () => {
    assert.equal(grounds().length, 1);
    assert.equal(win.handlers('size-changed'), 1);
    assert.equal(actor.handlers('notify::width'), 1);
    assert.equal(actor.handlers('notify::height'), 1);
    // beneath the window's own surfaces, over its frame
    const g = actor.get_first_child();
    assert.equal(g, grounds()[0]);
    assert.deepEqual([g.x, g.y, g.width, g.height], [24, 24, 620, 520]);
    return g;
};

// Power Saver: glass suspended, so no glass behind it, and _sync asks again
// every time: one ground, the theme's solid popover
glass._powerSaver = true;
for (let i = 0; i < 3; i++)
    glass._sync();
assert.equal(ground().opacity, 255);
glass._powerSaver = false;
// glass on, its Surface behind the menu: the box only measures
const surface = {key: actor, sync() {}, destroy() {}};
glass._surfaces.set(actor, surface);
glass._trackCommandMenu(actor);
assert.equal(ground().opacity, 0);
// the Glass switch off, or high contrast, with the menu open: solid
settings.glass = false;
glass._sync();
assert.equal(ground().opacity, 255);
settings.glass = true;
glass._trackCommandMenu(actor);
assert.equal(ground().opacity, 0);
a11y['high-contrast'] = true;
glass._sync();
assert.equal(ground().opacity, 255);
a11y['high-contrast'] = false;
// glass on with no Surface (none could be made): solid
glass._surfaces.delete(actor);
group.remove_child(actor);
glass._trackCommandMenu(actor);
assert.equal(ground().opacity, 255);
group.add_child(actor);

// a menu that closes takes its ground with it
settings.glass = false;
const other = menu();
glass._trackCommandMenu(other);
assert.equal(glass._menus.has(other), true);
other.destroy();
assert.equal(glass._menus.has(other), false);

// the extension off (or the lock): ground and handlers go, the window stays
const g = ground();
glass.destroy();
assert.equal(g.destroyed, true);
assert.deepEqual(actor.get_children().map(c => c.name), ['surfaces']);
assert.equal(win.handlers('size-changed'), 0);
assert.equal(actor.handlers('notify::width'), 0);
assert.equal(actor.handlers('notify::height'), 0);
console.log('ok');
JS
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    [ "${lines[-1]}" = ok ]
}

# bats test_tags=node
@test "glass: the command menu's glass is inside its window actor, so its overview preview has it" {
    need_node
    run shell_js <<'JS'
const {load, fake, provide, FakeActor, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
const settings = {'glass': true, 'window-glass': true, 'lighting': true, 'power-on': false, 'glow': false,
    'focus-brackets': false, 'glass-off-power-saver': true, 'glass-off-gaming': false};
const keys = vals => Object.assign(new Signals(), {get_boolean: k => !!vals[k], get_double: () => 0.5});
provide('main', fake('main', {
    sessionMode: Object.assign(new Signals(), {isLocked: false, isGreeter: false, currentMode: 'user'}),
    layoutManager: Object.assign(new Signals(), {uiGroup: new FakeActor(), panelBox: new Signals()}),
}));
const {Glass} = await load(`${process.env.EXT}/glass.js`);
const glass = Object.assign(Object.create(Glass.prototype), {
    _settings: keys(settings), _a11y: keys({'high-contrast': false}),
    _surfaces: new Map(), _windows: new Map(), _glassy: new WeakSet(),
});
Object.assign(globalThis, {get_window_actors: () => group.get_children(), display: fake('display'),
    workspace_manager: fake('workspace_manager'), stage: fake('stage'), compositor: fake('compositor')});
// what the Surface asks of an actor beyond what the fixture models
Object.assign(FakeActor.prototype, {remove_transition() {}, ease_property() {}, is_mapped: () => true,
    has_allocation: () => true, queue_repaint() {}});

// the window group, and the menu's window actor in it: its frame inside a
// buffer with room for its shadow, at (100, 56) on the stage
const group = new FakeActor({name: 'window group'});
group.apply_relative_transform_to_point = (_to, pt) => ({x: pt.x, y: pt.y});
const win = Object.assign(new Signals(), {
    get_frame_rect: () => ({x: 124, y: 80, width: 620, height: 520}),
    get_buffer_rect: () => ({x: 100, y: 56, width: 668, height: 568}),
    get_gtk_application_id: () => 'digital.arclight.Pulsar.Menu',
});
const actor = new FakeActor({meta_window: win, name: 'menu'});
actor.get_allocation_box = () => ({x1: 100, y1: 56, get_width: () => 668, get_height: () => 568});
actor.add_child(new FakeActor({name: 'surfaces'}));
group.add_child(actor);

glass._trackCommandMenu(actor);
const s = glass._surfaces.get(actor);
assert.ok(s, 'a Surface for the menu');
const ground = glass._menus.get(actor);
ground.apply_relative_transform_to_point = () => ({x: 24, y: 24});
// In the overview the window group is hidden and the window shows only
// as its previews: clones of the window actor, which paint what the actor
// holds and nothing beside it. The blur goes beneath the ground and the
// window's surfaces, the light over all of them, both inside the actor.
assert.deepEqual(group.get_children().map(c => c.name), ['menu']);
assert.deepEqual(actor.get_children(), [s._under, ground, actor.get_children()[2], s._over]);
assert.equal(actor.get_children()[2].name, 'surfaces');
// laid out in the actor's own coordinates, not at its place in the group
s._layout();
for (const m of [s._under, s._over])
    assert.deepEqual([m.x, m.y, m.width, m.height], [0, 0, 668, 568]);
// the frame, padded, inside the buffer
assert.deepEqual([s._backdrop.x + s._backdrop.width / 2, s._backdrop.y + s._backdrop.height / 2], [24 + 310, 24 + 260]);
assert.equal(ground.opacity, 0);
// asked again (every _sync): still one of each, where they were
glass._trackCommandMenu(actor);
assert.equal(actor.get_children().length, 4);
assert.equal(actor.get_first_child(), s._under);
// gone with the window
actor.destroy();
assert.equal(glass._surfaces.has(actor), false);
console.log('ok');
JS
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    [ "${lines[-1]}" = ok ]
}

# bats test_tags=node
@test "glass: locking again while the unlock slides away keeps one ground on the lock screen" {
    need_node
    run shell_js <<'JS'
const {load, fake, provide, FakeActor, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
provide('Gio', fake('Gio', {Settings: class { get_boolean() { return false; } }}));
globalThis.stage = Object.assign(new Signals(), {context: fake('context')});
// the unlock dialog, with GNOME's blurred wallpaper in it
const dialog = new FakeActor({width: 1920, height: 1080});
const wall = new FakeActor();
const blur = {enabled: true};
wall.add_effect_with_name('blur', blur);
dialog._backgroundGroup = new FakeActor();
dialog._backgroundGroup.add_child(wall);
dialog.add_child(dialog._backgroundGroup);
dialog._stack = dialog._clock = dialog._promptBox = new FakeActor();
provide('main', fake('main', {screenShield: {_dialog: dialog}, layoutManager: new Signals()}));
const {LockGlass} = await load(`${process.env.EXT}/glass.js`);
const on = {get_boolean: k => k === 'glass', get_double: () => 0.5};
const off = {get_boolean: () => false, get_double: () => 0.5};
const grounds = () => dialog.get_children().filter(c => c.get_effect('pulsar-blur'));

const first = new LockGlass(on);
assert.equal(grounds().length, 1);
assert.equal(blur.enabled, false);
// unlocked: the dialog slides away with the glass on it...
first.release();
// ...and the screen locks again before it has gone: the Shell reuses it
const second = new LockGlass(on);
assert.equal(grounds().length, 1);
assert.equal(dialog.has_style_class_name('pulsar-lock-glass'), true);
assert.equal(blur.enabled, false);
assert.equal(dialog.handlers('destroy'), 1);
// once more, with glass switched off meanwhile: GNOME's own lock screen
second.release();
new LockGlass(off);
assert.equal(grounds().length, 0);
assert.equal(dialog.has_style_class_name('pulsar-lock-glass'), false);
assert.equal(blur.enabled, true);
console.log('ok');
JS
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    [ "${lines[-1]}" = ok ]
}

# bats test_tags=node
@test "theme extension: a rebase leaves the windows' glass alone; turned off, it takes it back" {
    need_node
    run shell_js <<'JS'
const {load, fake, provide, fakeLoop, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
let released = 0, lockStopped = 0;
provide('glass', {
    Glass: class { static release() { released++; } destroy() {} },
    // stopReleased: the glass a lock screen's dialog kept after an unlock
    LockGlass: class { static stopReleased() { lockStopped++; } release() {} destroy() {} },
});
const loop = fakeLoop();
provide('GLib', fake('GLib', {...loop, PRIORITY_DEFAULT: 0, SOURCE_REMOVE: false}));
const UUID = 'pulsar-theme@arclight.digital';
// the Shell's ExtensionState (misc/extensionUtils.js)
provide('extensionUtils', {ExtensionState: {ACTIVE: 1, INACTIVE: 2, DEACTIVATING: 7}});
const ext = {state: 1};
provide('main', fake('main', {
    extensionManager: {lookup: uuid => (uuid === UUID ? ext : null)},
    sessionMode: Object.assign(new Signals(), {isLocked: false}),
}));
provide('extension', {
    Extension: class { get uuid() { return UUID; } getSettings() { return fake('settings'); } },
    InjectionManager: class { clear() {} },
});
const {default: Theme} = await load(`${process.env.EXT}/extension.js`);
const theme = new Theme();
theme.enable();

// an extension before it in the order turned off: the Shell turns this
// one off and on again, ACTIVE throughout
theme.disable();
theme.enable();
loop.run();
assert.equal(released, 0);
assert.equal(loop.sources.size, 0);
// a rebase whose enable() never comes: the windows go solid after all
theme.disable();
assert.equal(released, 0);
loop.run();
assert.equal(released, 1);
// turned off for real (the Shell has it DEACTIVATING): at once
theme.enable();
ext.state = 7;
theme.disable();
assert.equal(released, 2);
assert.equal(loop.sources.size, 0);
// every disable takes the lock screen's glass too: three so far
assert.equal(lockStopped, 3);
console.log('ok');
JS
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    [ "${lines[-1]}" = ok ]
}

# bats test_tags=node
@test "glass: a window GTK draws undecorated gets square glass, not a 16px rounded edge of its own" {
    need_node
    run shell_js <<'JS'
const {load, fake, provide, FakeActor, Signals, plainNode} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
globalThis.global = {stage: Object.assign(new Signals(), {context: fake('context')}), get_window_actors: () => []};
provide('Meta', fake('Meta', {WindowType: {NORMAL: 0, DIALOG: 3, MODAL_DIALOG: 4, UTILITY: 5}}));
const g = await load(`${process.env.EXT}/glass.js`, ['WindowGlass', 'WINDOW_RADIUS']);
const owner = {colors: Object.assign(new Signals(), {get_theme_node: () => plainNode}), forgetWindow() {}};
const radius = (frame, buffer, max = false) => {
    const win = Object.assign(new Signals(), {
        get_frame_rect: () => frame, get_buffer_rect: () => buffer,
        get_window_type: () => 0, is_fullscreen: () => false, is_maximized: () => max,
        maximized_horizontally: max, maximized_vertically: max,
    });
    return new g.WindowGlass(owner, Object.assign(new FakeActor(), {meta_window: win}))._blur._shapeRadius;
};
// a CSD window: its buffer holds its shadow around the frame
assert.equal(radius({x: 100, y: 100, width: 400, height: 300}, {x: 70, y: 70, width: 460, height: 360}), g.WINDOW_RADIUS);
assert.equal(g.WINDOW_RADIUS, 16);
// maximized: square
assert.equal(radius({x: 0, y: 0, width: 400, height: 300}, {x: 0, y: 0, width: 400, height: 300}, true), 0);
// set_decorated(false) (Faugus's splash): no .csd, no shadow, square corners
assert.equal(radius({x: 100, y: 100, width: 280, height: 160}, {x: 100, y: 100, width: 280, height: 160}), 0);
console.log('ok');
JS
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    [ "${lines[-1]}" = ok ]
}

# bats test_tags=node
@test "glass: a fresh blur partly redrawn where it reads takes its copy whole again; an old one patches around it" {
    need_node
    run shell_js <<'JS'
const {load, fake, provide, fakeLoop, FakeActor, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
globalThis.global = {stage: Object.assign(new Signals(), {context: fake('context')}), get_window_actors: () => []};
const loop = fakeLoop();
let now = 0;    // ms
provide('GLib', fake('GLib', {...loop, PRIORITY_HIGH: -100, SOURCE_REMOVE: false, get_monotonic_time: () => now * 1000}));
const [OUT, IN, PART] = [0, 1, 2];
provide('Mtk', fake('Mtk', {RegionOverlap: {OUT, IN, PART}, Rectangle: class { x = 0; y = 0; width = 0; height = 0; }}));
const g = await load(`${process.env.EXT}/glass.js`, ['LiveBlur', 'Views', 'FRESH_MS', 'TILE']);
assert.equal(g.TILE, 32);
// one 1920x1080 view at scale 1
const fb = {get_width: () => 1920, get_height: () => 1080, blit: () => true, draw_textured_rectangle() {}, flush() {}};
g.Views._map.set(fb, {x: 0, y: 0, w: 1920, h: 1080, scale: 1});
// a redraw clip of stage rects [x, y, w, h]
const region = (...rects) => ({
    contains_rectangle(q) {
        const holds = ([x, y, w, h]) => q.x >= x && q.y >= y && q.x + q.width <= x + w && q.y + q.height <= y + h;
        const meets = ([x, y, w, h]) => q.x < x + w && x < q.x + q.width && q.y < y + h && y < q.y + q.height;
        return rects.some(holds) ? IN : rects.some(meets) ? PART : OUT;
    },
});
// a menu's backdrop: 400x300 at (100, 100), the surface inside it BLUR_PAD in
const actor = Object.assign(new FakeActor({width: 400, height: 300}), {
    mapped: true, redraws: 0,
    get_transformed_position: () => [100, 100], get_transformed_size: () => [400, 300],
    is_in_clone_paint: () => false, get_paint_opacity: () => 255,
});
actor.queue_redraw = () => actor.redraws++;
const blur = new g.LiveBlur();
blur.vfunc_set_actor(actor);
blur.setShape([64, 64, 272, 172], 12);
let blurs = 0;
const pyramid = blur._blur;
blur._blur = function (...a) {
    blurs++;
    return pyramid.apply(this, a);
};
// one frame: whether it blurred afresh, and whether it asked for a redraw
const paint = (at, ...rects) => {
    now = at;
    const [b, d] = [blurs, actor.redraws];
    blur._paint(null, {get_framebuffer: () => fb, get_redraw_clip: () => region(...rects)}, actor);
    loop.run();
    return {blurred: blurs > b, redraw: actor.redraws > d};
};
const key = () => [...blur._states.values()][0].key[0];
const screen = [0, 0, 1920, 1080];
const self = [100, 100, 400, 300];         // its own box: a fade, or the redraw it asks for
const caret = [250, 250, 10, 10];          // inside one tile, under the surface
assert.ok(g.FRESH_MS >= 300 && g.FRESH_MS <= 500);

// first paint: the whole copy, young from now
assert.deepEqual(paint(0, screen), {blurred: true, redraw: false});
// young, a tile under the surface redrawn in part: no patch-and-blur of old
// pixels; the last blur, the copy taken whole next, and a redraw of all of it
assert.deepEqual(paint(16, caret), {blurred: false, redraw: true});
assert.ok(Number.isNaN(key()));
assert.deepEqual(paint(33, self), {blurred: true, redraw: false});
assert.equal(key(), 100);
// its own fade redraws its box: only the outer ring of tiles is partial
// (the clip has no pixel to spare there), which the blur never reads
assert.deepEqual(paint(50, self), {blurred: true, redraw: false});
// that retake did not make it young again: past FRESH_MS from the first
// copy, a partial tile is left as it is, and costs nothing
assert.deepEqual(paint(g.FRESH_MS + 1, caret), {blurred: false, redraw: false});
assert.equal(key(), 100);
// old, whole tiles beside a partial one are patched in as before
assert.deepEqual(paint(1000, [164, 164, 100, 100]), {blurred: true, redraw: false});

// hidden and shown again in place (a menu switched to along the top bar):
// taken whole, young again
actor.mapped = false;
actor.emit('notify::mapped');
actor.mapped = true;
assert.ok(Number.isNaN(key()));
assert.deepEqual(paint(2000, screen), {blurred: true, redraw: false});
assert.deepEqual(paint(2016, caret), {blurred: false, redraw: true});
console.log('ok');
JS
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    [ "${lines[-1]}" = ok ]
}

@test "glass: the terminal, the window ground and a floating dialog are one level, 80%" {
    glass_env
    reply 1.0
    # the ptyxis target runs where a ptyxis is on PATH; it is never run
    mkdir -p "${BATS_TEST_TMPDIR}/bin"
    printf '#!/bin/sh\nexit 0\n' > "${BATS_TEST_TMPDIR}/bin/ptyxis"
    chmod +x "${BATS_TEST_TMPDIR}/bin/ptyxis"
    PATH="${BATS_TEST_TMPDIR}/bin:$PATH"
    setkey /org/gnome/Ptyxis/profile-uuids "['old', 'mine']"
    setkey /org/gnome/Ptyxis/Profiles/old/opacity 0.85    # what an earlier release set
    setkey /org/gnome/Ptyxis/Profiles/mine/opacity 0.6    # the user's own
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    [ "$(key /org/gnome/Ptyxis/Profiles/old/opacity)" = 0.8 ]
    [ "$(key /org/gnome/Ptyxis/Profiles/mine/opacity)" = 0.6 ]
    grep -q -- '^  --window-bg-color: alpha(#[0-9a-f]*, 0.8);$' "$css"
    grep -q -- '^  --dialog-bg-color: alpha(#[0-9a-f]*, 0.8);$' "$css"
    # and in the terminal's color: Pulsar dark's background, not its window
    # (#0f1222), which left Text Editor lighter than btop beside it
    grep -q -- '^  --window-bg-color: alpha(#0b0e1a, 0.8);$' "$css"
    grep -A1 '^window\.view:not(\.fullscreen) {$' "$css" | grep -q '^  background-color: alpha(#0b0e1a, 0\.8);$'
    # views and the sidebar paint nothing over it, so nothing stacks past
    # 80%; bars of their own are solid in Pulsar dark's headerbar color
    grep -q -- '^  --headerbar-bg-color: #141830;$' "$css"
    ! grep -q -- '--headerbar-bg-color: alpha(' "$css" || false
    grep -q -- '^  --sidebar-bg-color: alpha(#[0-9a-f]*, 0);$' "$css"
    grep -q -- '^  --view-bg-color: alpha(#[0-9a-f]*, 0);$' "$css"
    # Text Editor's page: the scheme paints the text clear, the current line a tint
    scheme="$XDG_DATA_HOME/gtksourceview-5/styles/pulsar-pulsar-dark.xml"
    grep -q '<style name="text" foreground="#[0-9a-f]\{6\}" background="#[0-9a-f]\{6\}00"/>' "$scheme"
    grep -q '<style name="current-line" background="#[0-9a-f]\{6\}59"/>' "$scheme"
}

@test "glass: GTK 3 windows get the same 80% ground and the blur behind it; apps that draw their own window do not" {
    glass_env
    reply 1.0
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    css3="$XDG_CONFIG_HOME/gtk-3.0/gtk.css"
    # the window's ground, keyed on a real window and never fullscreen
    grep -A1 '^window\.background\.csd:not(\.fullscreen) {$' "$css3" | grep -q '^  background-color: alpha(#[0-9a-f]\{6\}, 0\.8);$'
    # views and sidebars paint nothing over it, selected rows keep their color
    grep -q '^window\.background\.csd:not(\.fullscreen) \.view:not(:selected), .*placessidebar.* {$' "$css3"
    # the named colors stay solid: Firefox reads them for its own toolbars
    grep -q '^@define-color theme_bg_color #[0-9a-f]\{6\};$' "$css3"
    grep -q '^@define-color window_bg_color #[0-9a-f]\{6\};$' "$css3"
    grep -q '^@define-color headerbar_bg_color #[0-9a-f]\{6\};$' "$css3"
    # GTK 3 alone too, as a Dark Style flip redoes it, with no GTK 4 pass first
    rm "$css3"
    python3 "$ENGINE" set pulsar --without gtk4 --no-restart >/dev/null
    grep -q '^window\.background\.csd:not(\.fullscreen) {$' "$css3"
    # glass off: none of it
    setkey /org/gnome/shell/extensions/pulsar-theme/window-glass false
    python3 "$ENGINE" set pulsar --no-restart >/dev/null
    ! grep -q 'csd:not(\.fullscreen)' "$css3" || false
}

# bats test_tags=node
@test "glass: the Shell blurs behind GTK 4 and GTK 3 windows, not behind GTK 3 apps that draw their own window" {
    need_node
    run shell_js <<'JS'
const {load, fake, provide, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
globalThis.global = {stage: Object.assign(new Signals(), {context: fake('context')}), get_window_actors: () => []};
provide('Meta', fake('Meta', {WindowType: {NORMAL: 0, DIALOG: 3, MODAL_DIALOG: 4, UTILITY: 5}}));
const g = await load(`${process.env.EXT}/glass.js`, ['WindowGlass']);
const m = (...libs) => libs.map(l => `7f00-7f01 r-xp 00000000 00:00 1 ${l}`).join('\n');
assert.equal(g.WindowGlass.glassyMaps(m('/usr/lib64/libgtk-4.so.1')), true);
assert.equal(g.WindowGlass.glassyMaps(m('/usr/lib64/libgtk-3.so.0')), true);
// Firefox, Electron/Chromium, CEF: GTK 3 loaded, window drawn by the app
assert.equal(g.WindowGlass.glassyMaps(m('/usr/lib64/libgtk-3.so.0', '/usr/lib64/firefox/libxul.so')), false);
assert.equal(g.WindowGlass.glassyMaps(m('/usr/lib64/libgtk-3.so.0', '/app/discord/libffmpeg.so')), false);
assert.equal(g.WindowGlass.glassyMaps(m('/usr/lib64/libgtk-3.so.0', '/steam/ubuntu12_64/libcef.so')), false);
// Sublime Text draws its editor, but its menu bar is GTK's and shows the ground
assert.equal(g.WindowGlass.glassyMaps(m('/usr/lib64/libgtk-3.so.0', '/app/extra/sublime_text/sublime_text')), true);
// a GTK 4 app is glass whatever else it maps
assert.equal(g.WindowGlass.glassyMaps(m('/usr/lib64/libgtk-4.so.1', '/usr/lib64/libffmpeg.so')), true);
assert.equal(g.WindowGlass.glassyMaps(m('/usr/lib64/libQt6Core.so.6')), false);
console.log('ok');
JS
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    [ "${lines[-1]}" = ok ]
}

# bats test_tags=node
@test "glass: every light is a spot; an edge is never lit along its whole width" {
    need_node
    run shell_js <<'JS'
const {load, fake, provide, Signals} = await import(process.env.HARNESS);
const {default: assert} = await import('node:assert/strict');
globalThis.global = {stage: Object.assign(new Signals(), {context: fake('context')}), get_window_actors: () => []};
provide('Meta', fake('Meta', {WindowType: {NORMAL: 0, DIALOG: 3, MODAL_DIALOG: 4, UTILITY: 5}}));
const g = await load(`${process.env.EXT}/glass.js`, ['lightSpot', 'commandMenuLight', 'LIGHT_PAD', 'LIGHT_MIN_DISTANCE']);
const [P, D, w, h, r] = [g.LIGHT_PAD, g.LIGHT_MIN_DISTANCE, 400, 120, 12];
// nothing opened it (a banner, a switcher, a dialog): the top edge's center
assert.deepEqual(g.lightSpot(null, w, h, r), [[P + w / 2, P - D], false]);
// the dash: the bottom edge's center
assert.deepEqual(g.lightSpot([P + 10, P + h + 50], w, h, r, 'bottom'), [[P + w / 2, P + h + D], false]);
// a source still picks its third: a button over the left of a menu
assert.deepEqual(g.lightSpot([P + 20, P - 30], w, h, r), [[P + r, P - D], false]);
// Pulsar Commands, opened by a key: lit above the middle of its top edge
assert.deepEqual(g.commandMenuLight(100, 50, 600), [400, 50 - D]);
console.log('ok');
JS
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    [ "${lines[-1]}" = ok ]
}

@test "a theme's slug is one word: one that could leave its folder isn't loaded or written; a name is one line" {
    local t="${BATS_TEST_TMPDIR}/themes/evil"
    mkdir -p "$t"
    printf 'slug = "../../../../escape"\nname = "x"\n[dark]\nbackground = "#000000"\nforeground = "#ffffff"\n' > "${t}/theme.toml"
    PULSAR_THEME_PATH="${BATS_TEST_TMPDIR}/themes" run python3 "$ENGINE" list
    [[ "$output" == *"broken"*"is not a-z, 0-9, - and _"* ]] || { echo "$output"; false; }
    PULSAR_THEME_PATH="${BATS_TEST_TMPDIR}/themes" run python3 "$ENGINE" render evil "${BATS_TEST_TMPDIR}/r"
    [ "$status" -ne 0 ] || { echo "$output"; false; }
    [ ! -e "${BATS_TEST_TMPDIR}/escape" ] && [ -z "$(find "${BATS_TEST_TMPDIR}" -name '*escape*')" ] || fail "wrote out of its folder"
    printf 'system: "base16"\nname: "Two\\nLines"\npalette:\n' > "${BATS_TEST_TMPDIR}/s.yaml"
    local i=0 c
    for c in 1d1f21 282a2e 373b41 969896 b4b7b4 c5c8c6 e0e0e0 ffffff cc6666 de935f f0c674 b5bd68 8abeb7 81a2be b294bb a3685a; do
        printf '  base0%X: "#%s"\n' "$i" "$c" >> "${BATS_TEST_TMPDIR}/s.yaml"; i=$((i + 1))
    done
    run python3 "$ENGINE" import base16 "${BATS_TEST_TMPDIR}/s.yaml" --name ../up --into "${BATS_TEST_TMPDIR}/themes"
    [ "$status" -ne 0 ] && [ ! -e "${BATS_TEST_TMPDIR}/up" ] || { echo "$output"; false; }
}

@test "lists in GVariant's own form: a string with a quote in it (printed in double quotes) is one item, not garbage" {
    run python3 -c '
import importlib.machinery as M, importlib.util as U, sys
l = M.SourceFileLoader("e", sys.argv[1]); m = U.module_from_spec(U.spec_from_loader("e", l)); l.exec_module(m)
print(m.parse_gv_list("[\x27a@b\x27, \"it\x27s\"]"), m.parse_gv_list("@as []"), m.parse_gv_list(""))' "$ENGINE"
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    [ "${lines[-1]}" = "['a@b', \"it's\"] [] []" ] || { echo "$output"; false; }
}

@test "a string list goes to dconf in a form it takes: an empty one typed (@as []), not an untyped []" {
    run python3 -c '
import importlib.machinery as M, importlib.util as U, sys
l = M.SourceFileLoader("e", sys.argv[1]); m = U.module_from_spec(U.spec_from_loader("e", l)); l.exec_module(m)
print(m.gv_list([])); print(m.gv_list(["a@b"]))' "$ENGINE"
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    [ "${lines[-2]}" = "@as []" ] && [ "${lines[-1]}" = "['a@b']" ] || { echo "$output"; false; }
    # and revert writes every such list through it
    [ "$(grep -c 'if rest else\|if keep else' "$ENGINE")" = 0 ]
    ! grep -nE 'dconf_write\([^)]*"\[" \+' "$ENGINE" || false
}

@test "a two-mode theme pinned to one mode (--variant) shows that mode's wallpaper in both slots" {
    fake_dconf
    # a two-mode theme with its wallpapers there (the image renders them; the
    # repo has none)
    local themes="${BATS_TEST_TMPDIR}/themes"
    mkdir -p "$themes"; cp -r "${PULSAR_THEME_PATH}/nord" "$themes/"
    mkdir -p "$themes/nord/backgrounds"
    for f in tide-dark tide-light nebula-dark nebula-light; do : > "$themes/nord/backgrounds/${f}.jxl"; done
    export PULSAR_THEME_PATH="$themes"
    python3 "$ENGINE" set nord --variant dark --no-restart >/dev/null
    [[ "$(key /org/gnome/desktop/background/picture-uri-dark)" == *-dark.jxl* ]] || { key /org/gnome/desktop/background/picture-uri-dark; false; }
    [ "$(key /org/gnome/desktop/background/picture-uri)" = "$(key /org/gnome/desktop/background/picture-uri-dark)" ] \
        || fail "$(key /org/gnome/desktop/background/picture-uri) vs $(key /org/gnome/desktop/background/picture-uri-dark)"
}
