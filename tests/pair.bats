#!/usr/bin/env bats
# pulsar machine pair: a phone onto this machine's SSH with a QR code.
#
# What is tested is the file sshd reads and the code the phone reads. That
# sshd honours restrict, the forced command and expiry-time is OpenSSH's;
# it was checked by hand against a Pulsar machine (a throwaway key ran no
# shell, no command and no forward, worked once, and stopped at its time).

setup() {
    PULSAR="${BATS_TEST_DIRNAME}/../cli/pulsar"
    unset PULSAR_SESSION_RECORD PULSAR_TTY PULSAR_SCRATCH PULSAR_AGENT_VIEW TMUX TMUX_PANE SSH_ORIGINAL_COMMAND
    export HOME="${BATS_TEST_TMPDIR}/home"
    mkdir -p "$HOME/.ssh"
    export PULSAR_AUTHORIZED_KEYS="$HOME/.ssh/authorized_keys"
    export PULSAR_PAIR_DIR="${BATS_TEST_TMPDIR}/pair"
    export PULSAR_PAIR_CLI=/usr/bin/pulsar
    # a host key of its own, not the machine's
    ssh-keygen -q -t ed25519 -N "" -f "${BATS_TEST_TMPDIR}/hostkey" >/dev/null
    export PULSAR_PAIR_HOSTKEY="${BATS_TEST_TMPDIR}/hostkey.pub"
    # sshd on, avahi off, one LAN address; no tailscale, no qrencode
    STUB="${BATS_TEST_TMPDIR}/bin"
    mkdir -p "$STUB"
    cat > "$STUB/systemctl" <<'EOF'
#!/bin/sh
case "$*" in
    *is-active*sshd*) [ -z "${STUB_SSHD_OFF:-}" ] ;;
    *) exit 3 ;;
esac
EOF
    cat > "$STUB/ip" <<'EOF'
#!/bin/sh
printf '1: lo    inet 127.0.0.1/8 scope host lo\n'
printf '2: enp3s0    inet 192.168.1.50/24 brd 192.168.1.255 scope global enp3s0\n'
printf '3: podman0    inet 10.88.0.1/16 scope global podman0\n'
EOF
    chmod +x "$STUB/systemctl" "$STUB/ip"
    # the tools pairing needs, and nothing else from the host's PATH that
    # would change the answer (tailscale, qrencode)
    for t in bash sh awk sed grep tr cut head tail cat date mkdir mktemp mv rm chmod jq ssh-keygen python3 \
             flock od base64 id hostname dirname basename realpath column sort wc env printf sleep stat cmp ln; do
        p=$(command -v "$t") && [ ! -e "$STUB/$t" ] && ln -s "$p" "$STUB/$t"
    done
    export PATH="$STUB"
    # someone else's key, which pairing must never touch
    printf 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOtherKeyOtherKeyOtherKeyOtherKeyOtherKe you@laptop\n' > "$PULSAR_AUTHORIZED_KEYS"
    cp "$PULSAR_AUTHORIZED_KEYS" "${BATS_TEST_TMPDIR}/before"
}

fail() { echo "$*" >&2; return 1; }

# start a pairing; sets ID and CODE
start() {
    run "$PULSAR" --json machine pair --start
    [ "$status" -eq 0 ] || fail "$output"
    ID=$(jq -r .id <<<"$output")
    CODE=$(jq -r .code <<<"$output")
}

# a phone's key, as `pair <type> <base64> <name>` asks for it
phone_key() {
    ssh-keygen -q -t ed25519 -N "" -f "${BATS_TEST_TMPDIR}/phone$1" >/dev/null
    cut -d' ' -f1,2 "${BATS_TEST_TMPDIR}/phone$1.pub"
}

accept() {
    SSH_ORIGINAL_COMMAND=$1 run "$PULSAR" machine pair --accept "$ID"
}

@test "a code: its throwaway key can only run --accept, and expires" {
    start
    [[ "$ID" =~ ^[a-z0-9]{12}$ ]] || fail "id: $ID"
    line=$(grep "pulsar-pairing-${ID}" "$PULSAR_AUTHORIZED_KEYS")
    [[ "$line" == "restrict,command=\"/usr/bin/pulsar machine pair --accept ${ID}\",expiry-time=\""*"Z\" ssh-ed25519 "* ]] \
        || fail "line: $line"
    # ten minutes from now, as sshd reads it (UTC)
    exp=$(sed -E 's/.*expiry-time="([0-9]{14})Z".*/\1/' <<<"$line")
    want=$(date -u -d "@$(( $(date +%s) + 600 ))" +%Y%m%d%H%M)
    [ "${exp:0:12}" = "$want" ] || [ "${exp:0:12}" = "$(date -u -d "@$(( $(date +%s) + 540 ))" +%Y%m%d%H%M)" ] \
        || fail "expiry ${exp}, wanted about ${want}"
    # the other key is untouched, and the file is sshd's mode
    head -n 1 "$PULSAR_AUTHORIZED_KEYS" | cmp - "${BATS_TEST_TMPDIR}/before" || fail "the first line changed"
    [ "$(stat -c %a "$PULSAR_AUTHORIZED_KEYS")" = 600 ]
}

@test "the code: user, port, the LAN address, the host key, and a seed whose public key is the throwaway line's" {
    start
    [[ "$CODE" == "pulsar-pair://v1?i=${ID}&"* ]] || fail "$CODE"
    run python3 - "$CODE" "$PULSAR_PAIR_HOSTKEY" <<'EOF'
import base64, sys, urllib.parse
q = dict(urllib.parse.parse_qsl(urllib.parse.urlparse(sys.argv[1]).query))
d = lambda s: base64.urlsafe_b64decode(s + "=" * (-len(s) % 4))
print(q["u"], q["p"], q["h"])
print(base64.b64encode(d(q["k"])).decode() == open(sys.argv[2]).read().split()[1])
print(len(d(q["s"])))
EOF
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "$(id -un) 22 192.168.1.50" ] || fail "${lines[0]}"
    [ "${lines[1]}" = True ]
    [ "${lines[2]}" = 32 ]
}

@test "accept: the phone's key goes in as an ordinary line, the throwaway one goes, once" {
    start
    key=$(phone_key a)
    accept "pair ${key} Nick's iPhone"
    [ "$status" -eq 0 ] || fail "$output"
    [ "$(jq -r .paired <<<"$output")" = true ]
    ! grep -q "pulsar-pairing-${ID}" "$PULSAR_AUTHORIZED_KEYS" || fail "the throwaway line is still there"
    grep -qxF "${key} pulsar-phone Nick's iPhone (paired $(date +%Y-%m-%d))" "$PULSAR_AUTHORIZED_KEYS" \
        || fail "$(cat "$PULSAR_AUTHORIZED_KEYS")"
    run "$PULSAR" machine pair --status "$ID"
    [ "$output" = "paired (Nick's iPhone)" ] || fail "$output"
    # the same code again: refused, nothing added
    accept "pair $(phone_key b) second"
    [ "$status" -eq 1 ] || fail "$output"
    [ "$(grep -c pulsar-phone "$PULSAR_AUTHORIZED_KEYS")" -eq 1 ]
}

@test "accept refuses anything but a phone's key, and keeps the code for a real one" {
    start
    for req in "" "id" "pair" "pair ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQC7 x" "pair ssh-ed25519 not-base64! x" \
               "pair ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGarbageGarbageGarbageGarbageGarbage x"; do
        accept "$req"
        [ "$status" -eq 1 ] || fail "accepted: '$req'"
    done
    ! grep -q pulsar-phone "$PULSAR_AUTHORIZED_KEYS" || fail "a phone line went in"
    grep -q "pulsar-pairing-${ID}" "$PULSAR_AUTHORIZED_KEYS" || fail "the code was used up"
    # a name is cut to what a label holds
    accept "pair $(phone_key a) \$(reboot); \`x\` <b>"
    [ "$status" -eq 0 ] || fail "$output"
    grep -q 'pulsar-phone reboot x b (paired' "$PULSAR_AUTHORIZED_KEYS" || fail "$(cat "$PULSAR_AUTHORIZED_KEYS")"
}

@test "an expired code is refused and its line goes; a cancelled one too" {
    export PULSAR_PAIR_SECONDS=0
    start
    unset PULSAR_PAIR_SECONDS
    accept "pair $(phone_key a) late"
    [ "$status" -eq 1 ] || fail "$output"
    [[ "$output" == *expired* ]] || fail "$output"
    cmp "$PULSAR_AUTHORIZED_KEYS" "${BATS_TEST_TMPDIR}/before" || fail "$(cat "$PULSAR_AUTHORIZED_KEYS")"
    start
    run "$PULSAR" machine pair --cancel "$ID"
    [ "$status" -eq 0 ] || fail "$output"
    cmp "$PULSAR_AUTHORIZED_KEYS" "${BATS_TEST_TMPDIR}/before" || fail "$(cat "$PULSAR_AUTHORIZED_KEYS")"
    run "$PULSAR" machine pair --status "$ID"
    [ "$output" = cancelled ] || fail "$output"
}

@test "list and revoke: by name or fingerprint, and only phones' lines" {
    start; accept "pair $(phone_key a) Phone A"
    start; accept "pair $(phone_key b) Phone B"
    run "$PULSAR" --json machine pair --list
    [ "$(jq -r '[.[].name] | join(",")' <<<"$output")" = "Phone A,Phone B" ] || fail "$output"
    fp=$(jq -r '.[1].fingerprint' <<<"$output")
    run "$PULSAR" machine pair --revoke "Phone A"
    [ "$status" -eq 0 ] || fail "$output"
    run "$PULSAR" machine pair --revoke "$fp"
    [ "$status" -eq 0 ] || fail "$output"
    cmp "$PULSAR_AUTHORIZED_KEYS" "${BATS_TEST_TMPDIR}/before" || fail "$(cat "$PULSAR_AUTHORIZED_KEYS")"
    run "$PULSAR" machine pair --revoke nobody
    [ "$status" -eq 1 ]
}

@test "the pairing folder and a code's QR image are the owner's alone, and the image goes once the code is used" {
    stub=$STUB/qrencode
    printf '#!/bin/sh\nwhile [ $# -gt 0 ]; do [ "$1" = -o ] && { printf png > "$2"; shift; }; shift; done\n' > "$stub"
    chmod +x "$stub"
    umask 022
    start
    [ -f "${PULSAR_PAIR_DIR}/${ID}.png" ] || fail "no image"
    [ "$(stat -c %a "$PULSAR_PAIR_DIR")" = 700 ] || fail "folder $(stat -c %a "$PULSAR_PAIR_DIR")"
    [ "$(stat -c %a "${PULSAR_PAIR_DIR}/${ID}.png")" = 600 ] || fail "image $(stat -c %a "${PULSAR_PAIR_DIR}/${ID}.png")"
    accept "pair $(phone_key a) Phone"
    [ "$status" -eq 0 ] || fail "$output"
    [ ! -e "${PULSAR_PAIR_DIR}/${ID}.png" ] || fail "the image outlived the code"
}

@test "no code while the SSH server is off, and it says how to turn it on" {
    export STUB_SSHD_OFF=1
    run "$PULSAR" machine pair --start
    [ "$status" -eq 1 ]
    [[ "$output" == *"sudo systemctl enable --now sshd"* ]] || fail "$output"
    cmp "$PULSAR_AUTHORIZED_KEYS" "${BATS_TEST_TMPDIR}/before"
}
