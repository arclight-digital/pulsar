# shellcheck shell=bash
# Part of pulsar (cli/pulsar reads it): `pulsar machine pair`, a phone onto
# this machine's SSH with a QR code and no typing.
#
# The code carries a throwaway Ed25519 key. Its line in authorized_keys can
# only run `pulsar machine pair --accept <id>` (restrict, a forced command)
# and expires on its own (expiry-time, OpenSSH 8.7+), used or not. The phone
# connects with it, checks this machine's host key against the one in the
# code, and sends the public half of its own key, made in its Keychain and
# never sent anywhere. --accept adds that key as an ordinary line, labelled
# "pulsar-phone <name>", and takes the throwaway line out. So nothing that
# can log in for good is ever on the screen.
#
# The code is a URL, pulsar-pair://v1?..., so the iPhone's Camera opens the
# app on it too:
#   i  the pairing's id           u  the user            p  the SSH port
#   h  addresses, comma-separated (LAN, then <host>.local, then Tailscale)
#   n  this machine's short name  k  its ed25519 host key (base64url)
#   s  the throwaway key's 32-byte seed (base64url)

PAIR_DIR=${PULSAR_PAIR_DIR:-${XDG_STATE_HOME:-$HOME/.local/state}/pulsar/pair}
PAIR_KEYS=${PULSAR_AUTHORIZED_KEYS:-$HOME/.ssh/authorized_keys}
PAIR_HOSTKEY=${PULSAR_PAIR_HOSTKEY:-/etc/ssh/ssh_host_ed25519_key.pub}
# the command the throwaway key may run; tests point it at a checkout
PAIR_CLI=${PULSAR_PAIR_CLI:-/usr/bin/pulsar}
PAIR_SECONDS=${PULSAR_PAIR_SECONDS:-600}
case "$PAIR_SECONDS" in ''|*[!0-9]*) PAIR_SECONDS=600 ;; esac
PAIR_PORT=${PULSAR_PAIR_PORT:-22}

pair_usage="usage: pulsar machine pair                show a code for the Pulsar Agents app to scan, and wait
       pulsar machine pair --start [--json]   make a code and return (the Agents app's Pair a Phone)
       pulsar machine pair --status <id> | --cancel <id>
       pulsar machine pair --list [--json]    the phones that can log in here
       pulsar machine pair --revoke <phone>   take one's key out (its name, or its key's fingerprint)"

pair_valid_id() { [[ "${1:-}" =~ ^[a-z0-9]{12}$ ]]; }

# one writer of authorized_keys and the pairings at a time
pair_lock() {
    # owner-only: a pending code's QR image holds its throwaway private key
    ( umask 077; mkdir -p "$PAIR_DIR" )
    chmod 700 "$PAIR_DIR"
    exec {pairlockfd}>"${PAIR_DIR}/.lock"
    flock -w 10 "$pairlockfd" || die "another pairing is changing ${PAIR_KEYS}; try again"
}
pair_unlock() { exec {pairlockfd}>&-; }

# authorized_keys without the lines a filter drops, written beside it and
# moved over it, so sshd never reads half a file. Under pair_lock.
pair_keys_filter() {
    local keep=$1 tmp
    [ -f "$PAIR_KEYS" ] || return 0
    tmp=$(mktemp "${PAIR_KEYS}.pulsar.XXXXXX") || die "could not write beside ${PAIR_KEYS}"
    awk "$keep" "$PAIR_KEYS" > "$tmp" || { rm -f "$tmp"; die "could not rewrite ${PAIR_KEYS}"; }
    chmod 600 "$tmp"
    mv -f "$tmp" "$PAIR_KEYS"
}

pair_keys_append() {
    local d; d=$(dirname "$PAIR_KEYS")
    mkdir -p "$d"
    [ "$PAIR_KEYS" != "$HOME/.ssh/authorized_keys" ] || chmod 700 "$d"
    # a file with no newline at its end would glue the new line onto the last
    if [ -s "$PAIR_KEYS" ] && [ -n "$(tail -c 1 "$PAIR_KEYS")" ]; then printf '\n' >> "$PAIR_KEYS"; fi
    printf '%s\n' "$1" >> "$PAIR_KEYS"
    chmod 600 "$PAIR_KEYS"
}

pair_state() { jq -r --arg k "$2" '.[$k] // empty' "${PAIR_DIR}/$1.json" 2>/dev/null; }

pair_set_state() {
    local id=$1 f="${PAIR_DIR}/$1.json"; shift
    jq -c "$@" "$f" > "${f}.tmp" && mv -f "${f}.tmp" "$f"
}

# a pending pairing past its time: its throwaway line goes (sshd already
# refuses it; this keeps the file tidy) and it reads expired. Under pair_lock.
pair_expire() {
    local f id now st exp
    now=$(date +%s)
    for f in "$PAIR_DIR"/*.json; do
        [ -e "$f" ] || continue
        id=$(basename "$f" .json)
        st=$(pair_state "$id" state); exp=$(pair_state "$id" expires)
        [ "$st" = pending ] && [ -n "$exp" ] && [ "$now" -ge "$exp" ] || continue
        pair_keys_filter "index(\$0, \" pulsar-pairing-${id}\") == 0"
        pair_set_state "$id" '.state = "expired"'
        rm -f "${PAIR_DIR}/${id}.png"
    done
}

# where the phone can reach this machine, best first
pair_addresses() {
    local -a out=()
    local a
    while read -r a; do
        [ -n "$a" ] && out+=("$a")
    done < <(ip -4 -o addr show scope global 2>/dev/null \
        | awk '$2 !~ /^(lo|docker|podman|virbr|veth|br-|cni|tailscale|tun|wg)/ { sub(/\/.*/, "", $4); print $4 }')
    if systemctl is-active --quiet avahi-daemon 2>/dev/null; then
        out+=("$(hostname -s 2>/dev/null | tr '[:upper:]' '[:lower:]').local")
    fi
    if have tailscale; then
        a=$(tailscale ip -4 2>/dev/null | head -n 1) && [ -n "$a" ] && out+=("$a")
        a=$(tailscale status --json 2>/dev/null | jq -r '.Self.DNSName // empty' 2>/dev/null) && a=${a%.} && [ -n "$a" ] && out+=("$a")
    fi
    [ ${#out[@]} -gt 0 ] || return 1
    local IFS=,
    printf '%s\n' "${out[*]}"
}

# base64 to base64url, no padding: the code is a URL
pair_b64url() { tr '+/' '-_' | tr -d '=\n'; }

# the 32-byte Ed25519 seed of an unencrypted OpenSSH private key file
pair_seed() {
    python3 -I - "$1" <<'EOF'
import base64, struct, sys
lines = open(sys.argv[1]).read().splitlines()
b = base64.b64decode("".join(l for l in lines if l and not l.startswith("-----")))
magic = b"openssh-key-v1\0"
assert b.startswith(magic)
o = len(magic)
def take(buf, at):
    n = struct.unpack(">I", buf[at:at + 4])[0]
    return buf[at + 4:at + 4 + n], at + 4 + n
cipher, o = take(b, o)
assert cipher == b"none", "encrypted key"
_kdf, o = take(b, o)
_opts, o = take(b, o)
o += 4                      # number of keys: one
_pub, o = take(b, o)
priv, o = take(b, o)
p = 8                       # two check ints
kind, p = take(priv, p)
assert kind == b"ssh-ed25519"
_pk, p = take(priv, p)
sk, p = take(priv, p)
sys.stdout.write(base64.urlsafe_b64encode(sk[:32]).decode().rstrip("="))
EOF
}

# --start: a code, its throwaway line in authorized_keys, and its state file
pair_start() {
    need jq; need ssh-keygen; need python3
    systemctl is-active --quiet sshd 2>/dev/null \
        || die "the SSH server is off, so a phone can't reach this machine; turn it on with: sudo systemctl enable --now sshd"
    [ -r "$PAIR_HOSTKEY" ] || die "no ed25519 host key at ${PAIR_HOSTKEY}"
    local hostkey addrs user host id tmp seed pub exp_at exp_ts code
    hostkey=$(awk '$1 == "ssh-ed25519" { print $2; exit }' "$PAIR_HOSTKEY")
    [ -n "$hostkey" ] || die "${PAIR_HOSTKEY} is not an ed25519 key"
    addrs=$(pair_addresses) || die "this machine has no network address a phone could use"
    user=$(id -un)
    host=$(hostname -s 2>/dev/null | tr '[:upper:]' '[:lower:]')
    id=$(od -An -N6 -tx1 /dev/urandom | tr -d ' \n')
    pair_valid_id "$id" || die "could not make a pairing id"
    tmp=$(mktemp -d) || die "could not make a folder for the key"
    if ! ssh-keygen -q -t ed25519 -N "" -C "pulsar-pairing-${id}" -f "${tmp}/key" >/dev/null 2>&1; then
        rm_tmp "$tmp"; die "ssh-keygen could not make a key"
    fi
    seed=$(pair_seed "${tmp}/key") || { rm_tmp "$tmp"; die "could not read the key ssh-keygen made"; }
    pub=$(cut -d' ' -f1,2 "${tmp}/key.pub")
    rm_tmp "$tmp"
    exp_ts=$(( $(date +%s) + PAIR_SECONDS ))
    exp_at=$(date -u -d "@${exp_ts}" +%Y%m%d%H%M%SZ)
    pair_lock
    pair_expire
    pair_keys_append "restrict,command=\"${PAIR_CLI} machine pair --accept ${id}\",expiry-time=\"${exp_at}\" ${pub} pulsar-pairing-${id}"
    code="pulsar-pair://v1?i=${id}&u=${user}&p=${PAIR_PORT}&h=${addrs}&n=${host}&k=$(printf '%s' "$hostkey" | base64 -d | base64 -w0 | pair_b64url)&s=${seed}"
    jq -n -c --arg id "$id" --argjson e "$exp_ts" --arg h "$host" \
        '{id: $id, state: "pending", expires: $e, host: $h}' > "${PAIR_DIR}/${id}.json"
    pair_unlock
    local png=""
    if have qrencode; then
        png="${PAIR_DIR}/${id}.png"
        ( umask 077; qrencode -t PNG -s 10 -m 2 -o "$png" -- "$code" ) 2>/dev/null || png=""
    fi
    if [ "${JSON:-0}" = 1 ]; then
        jq -n -c --arg id "$id" --arg c "$code" --argjson e "$exp_ts" --arg h "$host" --arg a "$addrs" --arg p "$png" \
            '{id: $id, code: $c, expires: $e, host: $h, addresses: ($a | split(",")), png: (if $p == "" then null else $p end)}'
    else
        PAIR_ID=$id PAIR_CODE=$code PAIR_EXPIRES=$exp_ts PAIR_ADDRS=$addrs
    fi
}

# --accept <id>: what the throwaway key runs. The phone's key comes in the
# command it asked for: "pair <type> <base64> [<phone name>]".
pair_accept() {
    local id=${1:-} req=${SSH_ORIGINAL_COMMAND:-} word="" type="" b64="" name="" fp now st exp
    pair_valid_id "$id" || die "not a pairing id"
    need jq; need ssh-keygen
    read -r word type b64 name <<<"$req" || true
    [ "$word" = pair ] || die "this key only pairs a phone (pulsar machine pair)"
    case "$type" in ssh-ed25519|ecdsa-sha2-nistp256) ;; *) die "a phone's key is ssh-ed25519 or ecdsa-sha2-nistp256" ;; esac
    [[ "$b64" =~ ^[A-Za-z0-9+/]{40,800}={0,2}$ ]] || die "that is not a public key"
    name=$(printf '%s' "${name:-phone}" | tr -cd "A-Za-z0-9 ._'-" | cut -c1-40)
    name=${name:-phone}
    fp=$(printf '%s %s\n' "$type" "$b64" | ssh-keygen -l -f - 2>/dev/null | awk '{ print $2 }') \
        || die "that is not a public key"
    [ -n "$fp" ] || die "that is not a public key"
    pair_lock
    [ -f "${PAIR_DIR}/${id}.json" ] || { pair_unlock; die "no pairing ${id}"; }
    st=$(pair_state "$id" state); exp=$(pair_state "$id" expires); now=$(date +%s)
    if [ "$st" != pending ] || [ "$now" -ge "${exp:-0}" ]; then
        pair_expire
        pair_unlock
        die "this code has expired or was used already; show a new one (pulsar machine pair)"
    fi
    # the throwaway line goes first: whatever happens next, it pairs once
    pair_keys_filter "index(\$0, \" pulsar-pairing-${id}\") == 0"
    grep -qF " ${b64} " "$PAIR_KEYS" 2>/dev/null || grep -qF " ${b64}" "$PAIR_KEYS" 2>/dev/null \
        || pair_keys_append "${type} ${b64} pulsar-phone ${name} (paired $(date +%Y-%m-%d))"
    pair_set_state "$id" --arg n "$name" --arg f "$fp" '.state = "paired" | .phone = $n | .fingerprint = $f'
    rm -f "${PAIR_DIR}/${id}.png"
    pair_unlock
    jq -n -c --arg u "$(id -un)" --arg h "$(hostname -s 2>/dev/null)" --arg n "$name" \
        '{paired: true, user: $u, host: $h, phone: $n}'
}

pair_status() {
    local id=${1:-}
    pair_valid_id "$id" || die "$pair_usage"
    need jq
    [ -f "${PAIR_DIR}/${id}.json" ] || die "no pairing ${id}"
    pair_lock; pair_expire; pair_unlock
    if [ "${JSON:-0}" = 1 ]; then
        jq -c '{id, state, phone, host}' "${PAIR_DIR}/${id}.json"
    else
        jq -r '.state + (if .phone then " (\(.phone))" else "" end)' "${PAIR_DIR}/${id}.json"
    fi
}

pair_cancel() {
    local id=${1:-}
    pair_valid_id "$id" || die "$pair_usage"
    need jq
    pair_lock
    pair_keys_filter "index(\$0, \" pulsar-pairing-${id}\") == 0"
    if [ "$(pair_state "$id" state)" = pending ]; then pair_set_state "$id" '.state = "cancelled"'; fi
    rm -f "${PAIR_DIR}/${id}.png"
    pair_unlock
    [ "${JSON:-0}" = 1 ] && jq -n -c --arg id "$id" '{id: $id, cancelled: true}' || true
}

# the phones that can log in: lines labelled "pulsar-phone <name> (paired <date>)"
pair_list() {
    need jq
    local rows='[]'
    # codes nobody used: their lines go once they expire
    if [ -d "$PAIR_DIR" ]; then pair_lock; pair_expire; pair_unlock; fi
    if [ -f "$PAIR_KEYS" ]; then
        rows=$(awk '{ for (i = 1; i <= NF; i++) if ($i == "pulsar-phone") { print; next } }' "$PAIR_KEYS" \
            | while IFS= read -r line; do
                fp=$(ssh-keygen -l -f - <<<"$line" 2>/dev/null | awk '{ print $2 }')
                name=$(sed -E 's/.* pulsar-phone (.*) \(paired ([0-9-]+)\)$/\1/' <<<"$line")
                jq -n -c --arg n "$name" --arg f "$fp" \
                    --arg d "$(sed -nE 's/.*\(paired ([0-9-]+)\)$/\1/p' <<<"$line")" \
                    '{name: $n, fingerprint: $f, paired: (if $d == "" then null else $d end)}'
            done | jq -s -c .)
    fi
    if [ "${JSON:-0}" = 1 ]; then printf '%s\n' "$rows"; return 0; fi
    [ "$rows" != '[]' ] || { printf 'no phones paired (pulsar machine pair)\n'; return 0; }
    jq -r '.[] | "\(.name)\t\(.fingerprint)\tpaired \(.paired // "?")"' <<<"$rows" | column -t -s $'\t'
}

pair_revoke() {
    local who=${1:-} matches fps tmp line fp
    [ -n "$who" ] || die "$pair_usage"
    need jq
    matches=$(JSON=1 pair_list | jq -c --arg w "$who" '[.[] | select(.name == $w or .fingerprint == $w)]')
    [ "$(jq length <<<"$matches")" -gt 0 ] || die "no paired phone called ${who} (pulsar machine pair --list)"
    fps=" $(jq -r '[.[].fingerprint] | join(" ")' <<<"$matches") "
    pair_lock
    tmp=$(mktemp "${PAIR_KEYS}.pulsar.XXXXXX") || die "could not write beside ${PAIR_KEYS}"
    while IFS= read -r line || [ -n "$line" ]; do
        case "$line" in
            *" pulsar-phone "*)
                fp=$(ssh-keygen -l -f - <<<"$line" 2>/dev/null | awk '{ print $2 }')
                case "$fps" in *" ${fp} "*) [ -n "$fp" ] && continue ;; esac ;;
        esac
        printf '%s\n' "$line"
    done < "$PAIR_KEYS" > "$tmp"
    chmod 600 "$tmp"
    mv -f "$tmp" "$PAIR_KEYS"
    pair_unlock
    if [ "${JSON:-0}" = 1 ]; then jq -c '{revoked: .}' <<<"$matches"; else
        jq -r '.[] | "removed \(.name) (\(.fingerprint))"' <<<"$matches"; fi
}

# no arguments: a code in the terminal, and wait for the phone
pair_interactive() {
    no_json "machine pair"
    PAIR_ID="" PAIR_CODE="" PAIR_EXPIRES="" PAIR_ADDRS=""
    pair_start
    local id=$PAIR_ID
    trap 'pair_cancel "$id" >/dev/null 2>&1; printf "\ncancelled; the code no longer works\n"; exit 130' INT TERM
    if have qrencode; then
        qrencode -t ansiutf8 -m 2 -- "$PAIR_CODE"
    else
        printf '(no qrencode here to draw the code; paste this into the app)\n'
    fi
    printf '\nScan this with the Pulsar Agents app on your phone, or its Camera.\n'
    printf 'It works once, until %s. Reachable at: %s\n' "$(date -d "@${PAIR_EXPIRES}" +%H:%M)" "${PAIR_ADDRS//,/, }"
    printf '%sCode:%s %s\n\n' "$C_DIM" "$C_RESET" "$PAIR_CODE"
    local st
    while :; do
        sleep 1
        st=$(JSON=0 pair_status "$id" 2>/dev/null) || st=""
        case "$st" in
            pending|"") continue ;;
            paired*) trap - INT TERM; printf '%sPaired%s %s\n' "$C_OK" "$C_RESET" "${st#paired }"; return 0 ;;
            *) trap - INT TERM; pair_cancel "$id" >/dev/null 2>&1; die "the code ${st}; run pulsar machine pair again" ;;
        esac
    done
}

cmd_machine_pair() {
    case "${1:-}" in
        "") pair_interactive ;;
        -h|--help) printf '%s\n' "$pair_usage" ;;
        --start) [ $# -eq 1 ] || die "$pair_usage"; pair_start
            [ "${JSON:-0}" = 1 ] || printf '%s\n%s\n' "$PAIR_ID" "$PAIR_CODE" ;;
        --accept) [ $# -eq 2 ] || die "$pair_usage"; pair_accept "$2" ;;
        --status) [ $# -eq 2 ] || die "$pair_usage"; pair_status "$2" ;;
        --cancel) [ $# -eq 2 ] || die "$pair_usage"; pair_cancel "$2" ;;
        --list) [ $# -eq 1 ] || die "$pair_usage"; pair_list ;;
        --revoke) [ $# -eq 2 ] || die "$pair_usage"; pair_revoke "$2" ;;
        *) die "$pair_usage" ;;
    esac
}
