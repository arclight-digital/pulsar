# Signing

Pulsar uses two unrelated keys to sign three artifacts:

| | signs | key | when |
|---|---|---|---|
| **kernel module** | `nvidia.ko` bytes | the MOK key shipped as `MOK.der` | during the image build |
| **image** | a published image digest | the release key (cosign) | on the build host, after the boot gate |
| **ISO** | an ISO's checksum manifest | the release key (cosign) | at the end of the weekly ISO build (`scripts/build-iso.sh`) |

Only the module signature involves Secure Boot. With Secure Boot on, a module
signed by a key the machine hasn't enrolled doesn't load, and replacing that
key means re-enrolling every machine (see "Rotating the module key").

Both private keys stay only on **halo** (the signing host, in
`arclight-infra`). The builder holds a bearer token and asks halo's signer over
the private network. This page is the contract halo's `signd` must meet. The
module-signing client is `sign-file-oracle` (`rust/pulsar-iso`, installed at
`/usr/libexec/pulsar/sign-file-oracle` in the image the NVIDIA build starts
from).

## Why the builder never holds the module key

Builders are short-lived VMs that download packages and run the
Containerfile, and one is rebuilt from this repo if it's compromised. If the
module key leaked from one, replacing it would mean a new `MOK.der` and
re-enrolling **every machine, at its console, at boot** through MokManager.

## API

### `POST /sign-module`

Takes module **bytes**, not a digest (`sign-file` builds CMS over the content).

```
Authorization: Bearer <token>
Content-Type: application/octet-stream
X-Pulsar-Hash-Algo: sha256          # sha256 | sha384 | sha512
X-Pulsar-Module: nvidia.ko          # advisory, for the audit log
<body: the uncompressed .ko>

200 application/octet-stream        # detached DER signature
401                                 # bad or missing token
413                                 # body over the limit
400                                 # not an ELF object, or unsupported hash
```

- Server: `sign-file -d <hash> <key> <cert> <module>` writes `<module>.p7s`;
  the client attaches it with `sign-file -s`.
- `sign-file` comes from `kernel-devel` (any version) on halo.
- Reject bodies not starting with `\x7fELF`.

### `GET /cert`

Returns halo's module-signing certificate, DER. Authenticated.

`sign-file` takes the signer identifier from the certificate it's given.
Signing against the committed `MOK.der` would make phase 5 of
`Containerfile.nvidia` compare the file with itself and pass even if halo held
a different key. With `/cert`, phase 5 proves the signing key belongs to the
certificate users enroll.

### Transport trust

`/cert` returns the **module-signing** cert. The API itself uses halo's
self-signed **transport** cert (SAN = its VPC address, `10.x`, which no public
CA issues for).

- The builder gets the transport cert as `PULSAR_SIGNER_CA_FILE`
  (`/etc/pulsar/halo-ca.pem` on a build host), passed to `scripts/build.sh` as
  `--signer-ca-file`, and into the one RUN that calls halo as a secret mount
  (keeps an absolute host path out of the context and the layers).
- Installing it on the build host is **not enough**: `podman build` uses the
  base image's CA bundle. The symptom is `curl: (60) ... self-signed
  certificate` at phase 3. `build.sh` refuses up front if the URL is
  `https:` and no readable CA file was given.
- Never `curl -k`: the bearer token travels on that connection, and whoever
  reads it can get modules signed until it expires or is revoked. Use a
  plain-http test signer locally instead.

### `POST /sign-blob`

Signs a small file with the release key. `scripts/build-iso.sh`
(`sign_manifest`) sends each ISO's checksum manifest:

```
Authorization: Bearer <token>
X-Pulsar-Name: <file name>
<body: the file's bytes>

200 application/json                # {"signature": "<base64>"}
```

`build-iso.sh` then verifies the signature against `keys/cosign.pub` and logs
it in Rekor itself.

### Endpoints this repo doesn't call

`POST /sign-image` (the build host sends a repository and digest after the
boot gate, and attaches the signature with `cosign attach signature`),
`POST /revoke` (ends a build's tokens) and `GET /healthz` (liveness, no
token) are specified in `arclight-infra`, `services/halo/signd`.

## `kmodtool` and `sig_key`

- **The signing macro fails silently.** `kmodtool`'s
  `%__kmodtool_modsign_install_post` skips signing, with no error, unless both
  `privkey` and `pubkey` exist. So phase 3 writes a placeholder at an unused
  path, and phase 5's verification is mandatory. Don't remove either.
- **`sig_key` isn't always the SKI.** It's whatever identifier `sign-file`
  embedded (in practice the certificate serial). Phase 5 accepts either.

## Where signing happens in the build

`brp-kmodsign` signs every uncompressed `.ko` **before** the RPM compresses it
to `.ko.xz`. `sign-file-oracle` replaces the kernel's `scripts/sign-file` at that
point. akmods isn't forked and the RPM isn't unpacked, so the rpmdb matches
what's installed.

```
builder                                  halo
  unsigned .ko  ──── POST /sign-module ───▶
                ◀─── detached DER sig ────   sign-file -d  (has the key)
  sign-file -s (attaches)
  brp-kmodsign verifies the trailer
  phase 5 verifies signer == MOK.der
```

## Failure behavior

Fail closed on module signing: an unreachable, unauthorized, or slow signer
fails module signing, the RPM, and the NVIDIA image, so an NVIDIA image with an
unloadable module never ships.

- At the start of a nightly, preflight checks `GET /cert` and stops the whole
  run (vanilla included) in minute 1 if `halo` is unreachable.
- If `halo` drops mid-build after preflight, `build.sh` holds the NVIDIA image
  back (exit 4) and vanilla ships alone (in gated mode, `buildd` still needs
  `halo` afterward to cosign-sign vanilla).

## Testing without halo

`scripts/pulsar-signer` runs the reference implementation of `/sign-module`
and `/cert` (rust/pulsar-signer), for testing the client without the real
key or host, and for checking halo's implementation against. It runs this
checkout's build of it, made by `scripts/release-programs` (podman and the
pinned toolchain image), or the build in `PULSAR_RUST_BIN`.

Its HTTP server is the `hyper` crate (1.x) on one tokio thread. A connection
carries one request. A request line or header that hyper can't parse gets 400
with an empty body, a path of 65535 bytes or more gets 414, and a head over
128 KiB or with more than 100 headers gets 431. A `Content-Length` over
`PULSAR_SIGNER_MAX_MB` gets 413 before any of the body is read. A client is
dropped with no reply when it takes more than 30 seconds to send its head,
sends nothing for 30 seconds in the middle of a module, or leaves its reply
unread for 30 seconds. hyper takes spaces and tabs off the ends of a header
value, so a token with a space after it is accepted.

```
# a throwaway key -- never the enrolled one
openssl req -new -x509 -newkey rsa:2048 -nodes -days 365 \
  -subj "/CN=test/" -keyout key.pem -outform DER -out cert.der

PULSAR_SIGNER_KEY=key.pem PULSAR_SIGNER_CERT=cert.der \
PULSAR_SIGNER_TOKEN_FILE=token.txt \
PULSAR_SIGNER_SIGN_FILE=/usr/src/kernels/$(uname -r)/scripts/sign-file \
  scripts/pulsar-signer
```

`pulsar-signer` defaults to `PULSAR_SIGNER_BIND=127.0.0.1` and refuses
`0.0.0.0`. When pointing `scripts/build.sh` (`podman build`) at a local
`pulsar-signer`, bind `PULSAR_SIGNER_BIND` to a non-loopback host IP reachable
from build containers and pass `http://<host-ip>:8099` as `--signer-url` (plain
`http://` does not require `--signer-ca-file`). See `docs/OPERATIONS.md` for
the full workstation release procedure.

Test through the real `brp-kmodsign` (it also exercises the guard and the
trailer check):

```
/usr/lib/rpm/brp-kmodsign <placeholder.priv> <cert.der> <moddir> <fakesrcdir>
```

with `<fakesrcdir>/scripts/sign-file` the shim and
`<fakesrcdir>/scripts/sign-file.real` the genuine binary.

## Rotating the module key

Requires a reboot per machine. In this order (reversed, NVIDIA machines lose
their display):

1. Generate the new keypair on halo; keep the old one.
2. Update `system_files/etc/pki/pulsar/MOK.der` to the new cert and merge.
   Phase 5 fails every build until it matches halo's `/cert`.
3. Build. New images ship modules signed by the new key.
4. On every machine: `mokutil --import /etc/pki/pulsar/MOK.der`, reboot, and
   enroll in MokManager, **before** booting the new image.
5. Once every machine is enrolled and booted, `mokutil --delete` the old cert
   and remove it from halo.

### Current state

`bd476ac` did step 2: the committed cert is
`O=Arclight Digital, CN=Pulsar Secure Boot Signing Key`
(SHA1 `71:c0:a5:0c:d2:21:1a:bd:e4:dd:27:c6:15:44:c3:26:3b:18:86:eb`), replacing
the akmods-generated `fedora_1784000352_fff45832`.

halo holds this keypair and serves this cert at `/cert`; if it didn't, every
NVIDIA build would fail at phase 5. halo was rebuilt on 2026-11-09 with the
same module key, so nothing needs to be enrolled again. Build 45.20261109.1
passed the boot gate in Secure Boot enforce mode on the NVIDIA image with
modules signed by it.

## The release key (cosign)

`keys/cosign.pub` and `system_files/etc/pki/containers/pulsar.pub` are the
same key (`rust/pulsar-tests/tests/signing-policy.rs` compares them). The release key has
signed the published images (`pulsar`, `pulsar-nvidia` on ghcr.io) since
2026-09-28, and signs each ISO's checksum manifest (through halo's `POST /sign-blob`). halo can't
reach the internet, so the build host logs each signature in Rekor
(rekor.sigstore.dev) before attaching it.

`build-iso.sh` verifies every ISO signature against `keys/cosign.pub` and its
Rekor entry and stops on a mismatch, so a new key on halo fails the weekly ISO
until both files follow it. On an installed system, `pulsar verify` checks the
booted image's digest against `/etc/pki/containers/pulsar.pub` and requires
its Rekor entry: a registry or network in between can strip that entry, which
the signature doesn't cover. `pulsar verify --allow-pre-rekor` checks a
signature from before Rekor logging on the key alone. Hosts don't enforce
signatures; there is no `policy.json`.

On 2026-11-09 halo was deleted, and its cosign private key had no copy, so
the key was replaced with one generated on the rebuilt halo. On 2026-11-10
every image the old key had signed was signed again with the new one, so
`keys/cosign.pub` verifies every published image, and the old key, kept as
`keys/cosign-before-2026-11-09.pub`, still verifies the old signatures. ISOs
published before the change are signed with the old key only.
