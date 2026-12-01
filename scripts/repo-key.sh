#!/bin/bash
# repo-key.sh <url> <fingerprint> <name>: a third-party repository's signing
# key for the image build, fetched and pinned.
#
# The key at <url> must be exactly one primary key, and that key's
# fingerprint must be <fingerprint>: a bundle with another key beside the
# right one passes an "is the right key in the rpmdb" check, and rpm imports
# every key in it. Then it goes in as /etc/pki/rpm-gpg/RPM-GPG-KEY-<name>,
# is imported, and the path is printed, for the repo file's
# gpgkey=file://... . A gpgkey= URL instead would let dnf fetch and trust
# whatever key the server hands over later, with no check at all (libdnf5
# imports a repo's keys on a signature it can't verify, and -y says yes).
#
# Exits 2 when the key can't be fetched (worth another try), 1 when it is
# the wrong key (not worth one: that is the server's answer).
set -euo pipefail

url=${1:?usage: repo-key.sh <url> <fingerprint> <name>}
want=${2:?usage: repo-key.sh <url> <fingerprint> <name>}
name=${3:?usage: repo-key.sh <url> <fingerprint> <name>}
case "$name" in *[!A-Za-z0-9._-]*) echo "repo-key: a name is letters, digits, . _ and -" >&2; exit 1 ;; esac
want=$(printf '%s' "$want" | tr '[:lower:]' '[:upper:]')
dir=${REPO_KEY_DIR:-/etc/pki/rpm-gpg}
dest="${dir}/RPM-GPG-KEY-${name}"

tmp=$(mktemp)
# gpg's own home, a fresh one: in an image build /root is a link to
# /var/roothome, which isn't there, and gpg can't make ~/.gnupg (the
# 2026-12-01 nightly read every key as "not an OpenPGP key")
GNUPGHOME=$(mktemp -d)
export GNUPGHOME
trap 'rm -f "$tmp"; rm -rf "$GNUPGHOME"' EXIT
fetched=0
for attempt in 1 2 3; do
    if curl -fsSL --retry 2 -o "$tmp" "$url"; then fetched=1; break; fi
    echo "repo-key: attempt ${attempt} to fetch ${url} failed" >&2
    [ "$attempt" -lt 3 ] && sleep "$((attempt * ${REPO_KEY_RETRY_S:-15}))"
done
[ "$fetched" = 1 ] || { echo "FATAL: could not fetch the ${name} key from ${url}" >&2; exit 2; }

# primary keys and the fingerprint that follows each (subkeys sign too, and
# are fine: they belong to the primary key)
colons=$(gpg --batch --show-keys --with-colons "$tmp" 2>/dev/null) \
    || { echo "FATAL: ${url} is not an OpenPGP key" >&2; exit 1; }
primaries=$(awk -F: '$1 == "pub" { want_fpr = 1; next }
                     $1 == "fpr" && want_fpr { print toupper($10); want_fpr = 0 }
                     $1 == "sub" { want_fpr = 0 }' <<<"$colons")
count=$(grep -c . <<<"$primaries" || true)
if [ "$count" != 1 ] || [ "$primaries" != "$want" ]; then
    echo "FATAL: the ${name} key at ${url} is not just ${want}; it holds:" >&2
    printf '  %s\n' "${primaries:-(no primary key)}" >&2
    exit 1
fi

mkdir -p "$dir"
install -m 0644 "$tmp" "$dest"
rpm --import "$dest"
printf '%s\n' "$dest"
