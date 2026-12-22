# Operations

This runbook is for the maintainer keeping Pulsar's nightly images and weekly ISOs running, including when the unattended build host (`helios`/`buildd`) or signing host (`halo`) is down.

## External dependencies and blast radius

| Service or host | Role | Credentials or config | What happens if it breaks |
|---|---|---|---|
| `halo` (`signd`, private VPC `10.x` HTTPS) | Signs `nvidia.ko` (`/sign-module`), images (`/sign-image`), and ISO manifests (`/sign-blob`) | `PULSAR_SIGNER_URL`, `PULSAR_SIGNER_TOKEN_FILE`, `PULSAR_SIGNER_CA_FILE` | Nightly preflight stops the build in minute 1. If `halo` drops mid-build, NVIDIA is held back (exit 4) and vanilla ships alone (gated builds still need `halo` to sign vanilla). Weekly preflight stops ISO builds before building. |
| `helios` / `buildd` + ephemeral builder VMs (`arclight-infra`) | Runs scheduled `scripts/nightly.sh`, `scripts/weekly.sh`, morning `driver-check`, boot-gate VMs, image signing, tag promotion, and `beacon.arclight.digital` | `/etc/pulsar/build.env`, provider API keys on `helios` | Automated builds stop and dead-man's switches alert by omission. End users stay on the last published GHCR image and `getpulsar.dev` stays online using its static build-time data. |
| GHCR (`ghcr.io/arclight-digital/*`) | Hosts `pulsar`, `pulsar-nvidia`, `pulsar-base`, `pulsar-rust`, and `pulsar-rpi` | `REGISTRY_AUTH_FILE` (GitHub PAT with `write:packages`) | Expired PAT fails nightly preflight upfront. Public pulls for installed hosts keep working unless GHCR itself is down. |
| Cloudflare R2 (`lighthouse.arclight.digital`) | Stores SPDX SBOMs (`pulsar/sbom/`), changelogs (`pulsar/changelog/`), and signed ISOs (`pulsar/iso/`) | `R2_CREDENTIALS_FILE` (or `AWS_ACCESS_KEY_ID` + `AWS_SECRET_ACCESS_KEY`), `R2_BUCKET`, `R2_ACCOUNT_ID` or `R2_ENDPOINT` | Bad R2 credentials fail both nightly and weekly preflight upfront (`aws s3api head-bucket`). Existing ISO downloads keep working. |
| `pulsar-site` + Cloudflare Workers (`getpulsar.dev`) | Static site rebuilt automatically when `publish.sh` pushes `src/data/{changelog,manifest}.json` and `upstream/` to `main` | `PULSAR_GIT_TOKEN_FILE` (GitHub PAT with push access to `arclight-digital/pulsar-site`) | Expired PAT fails nightly preflight upfront. Existing `getpulsar.dev` stays online. |
| Rekor (`rekor.sigstore.dev`) | Public transparency log for image and ISO signatures | `PULSAR_REKOR_URL` (anonymous HTTPS) | Weekly ISO signing retries 5 times then fails closed. Gated image signing fails on `buildd`. Installed hosts still update with `bootc`, though `pulsar verify` requires `--allow-pre-rekor` for unlogged signatures. |
| Healthcheck pings | Dead-man's switches alerting when scheduled runs stop | `PULSAR_HEALTHCHECK_URL` (nightly), `PULSAR_ISO_HEALTHCHECK_URL` (weekly) | Ping failure logs a warning and does not fail the build. |
| Third-party build repos | RPM Fusion (`free`, `nonfree`, `nvidia-driver`), `bieszczaders/kernel-cachyos-addons` COPR (`scx-scheds`), `mise.jdx.dev`, `nvidia.github.io` (Container Toolkit), Flathub | GPG fingerprints pinned in `build/pulsar-build/src/steps/` and `Containerfile.nvidia` | `mesa-va-drivers-freeworld` and `copr-scx` fail soft on network outages after 3 retries (GPG key mismatch always fails closed). NVIDIA repo failures hold NVIDIA back while vanilla ships. RPM Fusion `free` (`ffmpeg`) or `mise` outages stop the nightly after 3 retries. |

## Secret and token renewal

| Secret | Required scope or format | Where it is checked | How to test before midnight |
|---|---|---|---|
| GHCR push PAT (`REGISTRY_AUTH_FILE`) | Classic PAT with `write:packages` (or fine-grained PAT with Packages read/write on `arclight-digital`) in Docker `auth.json` | `nightly.sh --preflight` checks `/user` and `x-oauth-scopes`, warns < 14 days before expiry | `PULSAR_CHANNEL=scheduled IMAGE=ghcr.io/arclight-digital/pulsar IMAGE_NVIDIA=ghcr.io/arclight-digital/pulsar-nvidia REGISTRY_AUTH_FILE=/path/to/auth.json ./scripts/nightly.sh --preflight` |
| `pulsar-site` push PAT (`PULSAR_GIT_TOKEN_FILE`) | Push access to `arclight-digital/pulsar-site` | `nightly.sh --preflight` checks `/repos/arclight-digital/pulsar-site` `permissions.push`, warns < 14 days before expiry | Add `PULSAR_GIT_TOKEN_FILE=/path/to/site.token` to the command above |
| R2 API token (`R2_CREDENTIALS_FILE`) | Object Read & Write on the R2 bucket (`R2_ACCESS_KEY_ID`, `R2_SECRET_ACCESS_KEY`, `R2_BUCKET`, `R2_ACCOUNT_ID` or `R2_ENDPOINT`) | `nightly.sh --preflight` and `weekly.sh --preflight` run `aws s3api head-bucket` | Add `R2_CREDENTIALS_FILE=/path/to/r2.env` to `nightly.sh --preflight` or `weekly.sh --preflight` |
| `halo` signer bearer token (`PULSAR_SIGNER_TOKEN_FILE`) | Minted per build by `helios` (HMAC-SHA256 `pb1.<scope>.<build>.<expiry>.<hex>`) | `nightly.sh --preflight` calls `GET <PULSAR_SIGNER_URL>/cert` (`module` scope); `weekly.sh --preflight` sends an empty `POST <PULSAR_SIGNER_URL>/sign-blob` (`blob` scope, expecting HTTP 400) | Add `PULSAR_SIGNER_URL`, `PULSAR_SIGNER_TOKEN_FILE`, and `PULSAR_SIGNER_CA_FILE` to `--preflight` |

In gated mode (`PULSAR_GATE=1`), expiring-token warnings print as `gate: warning ...` immediately before `gate: handoff <version>` and `gate: pending <version>`.

## Offline backups for the two irreplaceable keys

Keep encrypted offline copies (password manager plus a separate offline drive) of both private keys held on `halo`:

1. **Module signing key (MOK)** matching `system_files/etc/pki/pulsar/MOK.der` (expires `2036-08-03`). Losing it forces generating a new keypair, committing a new `MOK.der`, and running `mokutil --import` plus MokManager console enrollment on every NVIDIA machine before booting new images (`docs/SIGNING.md`).
2. **Release signing key (cosign)** matching `keys/cosign.pub` and `system_files/etc/pki/containers/pulsar.pub`. Losing it forces generating a new cosign keypair, updating both committed public keys, and re-signing existing tags (see `docs/SIGNING.md` for the 2026-11-09 precedent).

Everything else (`helios`, builder VMs, GHCR tokens, R2 tokens, `pulsar-site` tokens) can be recreated from GitHub, Cloudflare, and this repository.

## Emergency release from a workstation (no `buildd`, no `halo`)

Use this procedure if `helios` or `halo` is down and you need to ship a vanilla + NVIDIA update or weekly ISO directly from a Linux machine with `podman`, `skopeo`, `oras`, `aws`, `cosign`, and `image-builder`.

### 1. Start the local module signer (`scripts/pulsar-signer`)

`scripts/pulsar-signer` binds `127.0.0.1` by default and refuses `0.0.0.0`, while `podman build` runs in a container where `127.0.0.1` is the build container rather than your host. Bind `PULSAR_SIGNER_BIND` to a container-reachable host IP (such as your bridge or LAN address) and allow port `8099` from container networks while building.

```bash
printf '%s\n' "$(openssl rand -hex 32)" > /tmp/local-signer.token
chmod 600 /tmp/local-signer.token

HOST_IP=192.168.1.50   # replace with a non-loopback IP reachable from podman build
PULSAR_SIGNER_BIND="${HOST_IP}" \
PULSAR_SIGNER_PORT=8099 \
PULSAR_SIGNER_KEY=/path/to/backup/mok.key \
PULSAR_SIGNER_CERT=/path/to/repo/system_files/etc/pki/pulsar/MOK.der \
PULSAR_SIGNER_TOKEN_FILE=/tmp/local-signer.token \
PULSAR_SIGNER_SIGN_FILE="/usr/src/kernels/$(uname -r)/scripts/sign-file" \
  ./scripts/pulsar-signer
```

`Containerfile.nvidia` Phase 5 verifies every built module against `system_files/etc/pki/pulsar/MOK.der`, so the key must match the committed cert.

### 2. Run an ungated nightly (`PULSAR_GATE=0`)

`PULSAR_GATE=0` runs `check.sh`, preflight, `next-version.sh`, `build.sh --variant all --push`, floating tag promotion (`:<fedora>` and `:latest`), and `publish.sh` (SBOMs, R2 uploads, and `pulsar-site` `main` commit) in one command without `buildd`. Plain `http://` URLs do not require `PULSAR_SIGNER_CA_FILE`.

```bash
export IMAGE=ghcr.io/arclight-digital/pulsar
export IMAGE_NVIDIA=ghcr.io/arclight-digital/pulsar-nvidia
export PULSAR_CHANNEL=scheduled
export PULSAR_GATE=0
export PULSAR_BUILD_WORK=/var/tmp/pulsar-build
export REGISTRY_AUTH_FILE=/path/to/ghcr-auth.json
export R2_CREDENTIALS_FILE=/path/to/r2.env
export PULSAR_GIT_TOKEN_FILE=/path/to/site.token
export PULSAR_SIGNER_URL="http://${HOST_IP}:8099"
export PULSAR_SIGNER_TOKEN_FILE=/tmp/local-signer.token

# Check all credentials first:
./scripts/nightly.sh --preflight

# Build, push, and publish:
./scripts/nightly.sh
```

If you only need to ship vanilla (no MOK backup available), build and push vanilla directly with `scripts/build.sh --variant vanilla --version <V> --image "${IMAGE}" --push`.

### 3. Sign the pushed image digests locally with cosign

Image signing lives on `buildd` in normal operation (`docs/SIGNING.md`). After an ungated workstation build, sign the two published digests recorded under `${PULSAR_BUILD_WORK}/digest-{vanilla,nvidia}`:

```bash
for variant in vanilla nvidia; do
  [ -f "${PULSAR_BUILD_WORK}/digest-${variant}" ] || continue
  ref="$(cat "${PULSAR_BUILD_WORK}/digest-${variant}")"
  cosign sign --yes --key /path/to/backup/cosign.key "${ref}"
done
```

Verify both images with `cosign verify --key keys/cosign.pub ghcr.io/arclight-digital/pulsar:latest` (and `pulsar-nvidia:latest`).

### 4. Build and publish signed weekly ISOs without `halo`

`scripts/build-iso.sh --cosign-key` (or `PULSAR_COSIGN_KEY` with `scripts/weekly.sh`) signs manifests locally with your backup cosign private key, records them in Rekor, verifies them against `keys/cosign.pub`, and updates `-latest` on R2:

```bash
sudo env \
  IMAGE=ghcr.io/arclight-digital/pulsar \
  IMAGE_NVIDIA=ghcr.io/arclight-digital/pulsar-nvidia \
  PULSAR_CHANNEL=scheduled \
  PULSAR_ISO_WORK=/var/tmp/pulsar-iso \
  R2_CREDENTIALS_FILE=/path/to/r2.env \
  PULSAR_COSIGN_KEY=/path/to/backup/cosign.key \
  ./scripts/weekly.sh --preflight

sudo env \
  IMAGE=ghcr.io/arclight-digital/pulsar \
  IMAGE_NVIDIA=ghcr.io/arclight-digital/pulsar-nvidia \
  PULSAR_CHANNEL=scheduled \
  PULSAR_ISO_WORK=/var/tmp/pulsar-iso \
  R2_CREDENTIALS_FILE=/path/to/r2.env \
  PULSAR_COSIGN_KEY=/path/to/backup/cosign.key \
  ./scripts/weekly.sh
```

To build a single unsigned local ISO for testing (no R2, no cosign key), run `sudo ./scripts/build-installer-iso.sh --variant vanilla --image ghcr.io/arclight-digital/pulsar:latest --out /var/tmp/iso-out`.

## Repository boundaries and optional surfaces

### Separate repositories

- `arclight-digital/pulsar` (this repo): OS images, Rust programs, tests, local `check.sh`, `nightly.sh`, `weekly.sh`, `build.sh`, `publish.sh`, `build-iso.sh`, and `pulsar-signer`.
- `arclight-digital/arclight-infra`: `helios`/`buildd`, `halo` (`services/halo/signd`), ephemeral builder provisioning, and boot-gate VM scripts (`services/builder/{run-gate.sh,gate-check.sh}`). Local `scripts/boot-check` and `scripts/signer-check` look for `../infra` (override with `--infra DIR`).
- `arclight-digital/pulsar-site`: Astro site deployed to Cloudflare Workers. `publish.sh` reads its `upstream.list`, so check `upstream.list` before renaming or deleting files under `assets/` or `docs/`.
- `arclight-digital/gamescale`: Separate repo pinned by tag and SHA-256 in `Containerfile` and `build/pulsar-build/src/steps/gamescale.rs`.

### Lights-on maintenance tiers inside this repo

- **Critical path (nightly + weekly):** `Containerfile`, `Containerfile.nvidia`, `Containerfile.installer`, `build/pulsar-build/`, `rust/pulsar-release/`, `rust/pulsar-iso/`, `rust/pulsar-gate/`, `rust/pulsar-cli/`, `rust/pulsar-theme/`, `rust/pulsar-install*`, `system_files/`, `patches/nvidia-open/`, `rust/toolchain/Containerfile`.
- **Optional / non-blocking surfaces:**
  - `Containerfile.rpi` and `system_files.rpi/`: Manual arm64 builds only (`docs/raspberry-pi.md`); never runs in scheduled nightlies.
  - `iso-config.toml` and `PULSAR_ISO_KIND=anaconda`: Kept as a fallback when `image-builder` breaks; not used by default weekly builds.
  - `ios/` (and any local `mobile/` prototypes): Built outside Linux; ignored by OS builds and `check.sh`.
  - `rust/pulsar-agents/`, `rust/pulsar-mcp/`, `rust/pulsar-agent-gate/`: Compiled as workspace members during `Containerfile` and `check.sh`. Leave untouched in maintenance mode except for `vte4`/`rusqlite`/`prost` compatibility updates during Fedora toolchain bumps.
