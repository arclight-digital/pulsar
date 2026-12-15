# Upgrading Pulsar

Ordered checklists for the five recurring maintenance events: Fedora major releases, GNOME Shell major releases, Rust toolchain rebuilds, NVIDIA driver/patch changes, and Flatpak runtime bumps.

## 1. Fedora major version bump (`N -> N+1`)

Do not bump `FEDORA_VERSION` until upstream third-party repos publish Fedora `N+1` packages.

### Step 1: Check upstream readiness

1. Confirm `quay.io/fedora-ostree-desktops/silverblue:<N+1>` exists (`skopeo inspect docker://quay.io/fedora-ostree-desktops/silverblue:<N+1>`).
2. Confirm RPM Fusion has published `rpmfusion-free-release-<N+1>.noarch.rpm` and `rpmfusion-nonfree-release-<N+1>.noarch.rpm`, and Fedora's `distribution-gpg-keys` carries their Fedora `<N+1>` keys.
3. Confirm `bieszczaders/kernel-cachyos-addons` COPR has a `fedora-<N+1>-x86_64` chroot (if not, `copr-scx` degrades gracefully after 3 retries and skips `scx-scheds`).
4. Check which GNOME Shell major Silverblue `<N+1>` ships:
   ```bash
   podman run --rm quay.io/fedora-ostree-desktops/silverblue:<N+1> gnome-shell --version
   ```
   If the Shell major moved, follow Section 2 (`gamescale`, `stock-states`, `theme-gate`) before pushing.

### Step 2: Rebuild and pin the Rust toolchain (`pulsar-rust`)

Follow Section 3 to rebuild `rust/toolchain/Containerfile` on Fedora `<N+1>`, update `rust/Cargo.lock`, and pin the new `ghcr.io/arclight-digital/pulsar-rust@sha256:...` digest in `Containerfile`, `Containerfile.nvidia`, and `scripts/shader-render.Containerfile`.

### Step 3: Bump `FEDORA_VERSION` across the repo

`pulsar-release`, `driver-check`, and `boot-check` read their default Fedora version directly from `Containerfile`. Update these remaining files (enforced in lockstep by `lint-containerfile.rs`):

- `Containerfile` (`ARG FEDORA_VERSION=<N+1>`)
- `Containerfile.nvidia` (`ARG FEDORA_VERSION=<N+1>`)
- `Containerfile.rpi` (`ARG FEDORA_VERSION=<N+1>`)
- `rust/toolchain/Containerfile` (`FROM quay.io/fedora/fedora:<N+1>@sha256:...`)
- `system_files/usr/share/pulsar/distrobox.ini` (`fedora-toolbox:<N+1>`)
- `system_files/usr/lib/os-release` (`PRETTY_NAME`, `VERSION`, `VERSION_ID`, `CPE_NAME`)
- `rust/pulsar-cli/src/sandbox.rs` (fallback string when `/etc/os-release` is unreadable)
- `system_files/usr/share/pulsar/AGENTS.md` and `docs/raspberry-pi.md` (prose references)

### Step 4: Test before merging to `main`

1. Run `FEDORA_VERSION=<N+1> ./scripts/driver-check.sh` to confirm `akmod-nvidia-open` and `patches/nvidia-open/series` build against Silverblue `<N+1>`'s kernel.
2. Build vanilla locally (`./scripts/build.sh --variant vanilla`) and run the theme gate (`tests/theme-gate/README.md`) if GNOME or GTK/libadwaita changed.
3. Verify builder-VM compatibility: check `ldd` / glibc symbol requirements of host-executed binaries built inside `pulsar-rust` (`pulsar-launch`, `pulsar-gate`, `pulsar-release`, `pulsar-iso`) against the Fedora version running on your ephemeral builder VMs (`arclight-infra`). Upgrade the builder VM base image before merging if glibc bumped past it.
4. Check live ISO SELinux types: if Fedora `<N+1>` adds SELinux types unknown to the ISO builder's host kernel, either upgrade the ISO builder to Fedora `<N+1>` or keep `PULSAR_ISO_PERMISSIVE=1` (already set by `weekly.sh`).
5. Run `./scripts/check.sh` (which checks `FEDORA_VERSION` consistency, `rust/toolchain/Containerfile` lockstep, all workspace Rust tests, and all 47 `pulsar-tests` targets).

---

## 2. GNOME Shell major version bump (`M -> M+1`)

`Containerfile` and `Containerfile.installer` refuse to build when any shipped extension does not declare the image's GNOME Shell major. Bump `shell-version` only after verifying the new Shell.

1. **Update `gamescale` first:** Tag a release in `arclight-digital/gamescale` whose `extension/metadata.json` declares Shell `M+1`, then update `ARG GAMESCALE_VERSION` in `Containerfile` and the 10 SHA-256 hashes in `build/pulsar-build/src/steps/gamescale.rs`.
2. **Check stock Shell CSS and login CSS:**
   - Extract `/usr/share/gnome-shell/gnome-shell-theme.gresource` from the new Silverblue image and run `stock-states check` (`rust/theme-gate/src/bin/stock-states.rs`, `PULSAR_STOCK_GRESOURCE=...`).
   - If stock selectors or state grays changed, update `ALLOW` / `FAMILIES` in `stock-states.rs` and regenerate lines `3-972` of `system_files/usr/share/pulsar/theme/templates/gnome-shell.css` with `stock-states emit`.
   - Check `system_files/usr/share/pulsar/theme/templates/gnome-shell-glow.css` and `rust/pulsar-login-css/src/main.rs` (`KEEP`, `SCOPE`, and stock gray hexes) against the new Shell stylesheet.
3. **Check `glass.js` and `extension.js` in the headless theme gate:**
   - `extension.js` isolates `Glass` / `LockGlass` constructor failures and `glass.js` isolates every Shell prototype hook through `safeOverride`, logging `pulsar-theme: glass: ...` warnings instead of crashing Shell CSS theming.
   - Run `rust/target/release/gate localhost/pulsar:<tag>` (`tests/theme-gate/README.md`). Every `pulsar-theme:` warning or `JS ERROR` fails the gate and points directly to the renamed private property or changed Cogl/Clutter API.
   - Check `system_files.installer/usr/share/gnome-shell/extensions/pulsar-live@arclight.digital/extension.js` (`Main.layoutManager._startingUp`, `Main.overview.hide()`).
   - Check `rust/pulsar-theme/src/engine.rs` if GNOME Shell changed numeric `ExtensionState` enum values returned by `org.gnome.Shell.Extensions.GetExtensionInfo`.
4. **Bump `shell-version` in lockstep** (enforced by `rust/pulsar-tests/tests/iso-installer.rs`):
   - `system_files/usr/share/gnome-shell/extensions/pulsar-theme@arclight.digital/metadata.json`
   - `system_files.installer/usr/share/gnome-shell/extensions/pulsar-live@arclight.digital/metadata.json`
5. Run `./scripts/check.sh`.

---

## 3. Rust toolchain rebuild (`pulsar-rust`)

`rust/toolchain/Containerfile` pins Fedora's `rust`, `cargo`, `glibc-static`, and every packaged `crate(...)` RPM so every build of a commit compiles offline (`cargo build --offline --locked`) with the same bits.

1. Pick a Fedora base digest (`skopeo inspect --raw docker://quay.io/fedora/fedora:<N>`) and update `FROM` in `rust/toolchain/Containerfile`.
2. Build and push the x86_64 image:
   ```bash
   podman build --pull=always -f rust/toolchain/Containerfile -t ghcr.io/arclight-digital/pulsar-rust:latest rust/toolchain
   podman push --digestfile /tmp/pulsar-rust.digest ghcr.io/arclight-digital/pulsar-rust:latest
   cat /tmp/pulsar-rust.digest
   ```
3. Update all three pinned digests in lockstep (verified by `lint-containerfile.rs`):
   - `Containerfile` (`FROM ghcr.io/arclight-digital/pulsar-rust@sha256:... AS rust`)
   - `Containerfile.nvidia` (`FROM ghcr.io/arclight-digital/pulsar-rust@sha256:... AS rust`)
   - `scripts/shader-render.Containerfile` (`FROM ghcr.io/arclight-digital/pulsar-rust@sha256:...`)
4. Refresh `rust/Cargo.lock` offline inside the new toolchain container (and update major version bounds in `rust/*/Cargo.toml` if Fedora bumped `gtk4`, `libadwaita`, `vte4`, `rusqlite`, `prost`, `nix`, or `ureq`):
   ```bash
   podman run --rm --network none --security-opt label=disable \
     -v "$PWD/rust:/src" -e CARGO_HOME=/tmp/cargo -w /src \
     ghcr.io/arclight-digital/pulsar-rust@sha256:<new-digest> \
     cargo update --offline
   ```
5. Check `rust/pulsar-agents/src/app/sourceview.rs` (`libgtksourceview-5.so.0`) and `win.rs` (`vte_terminal_ref_termprop_uri`) if GTK/VTE bindings moved.
6. Run `./scripts/check.sh`. It verifies that `rust/toolchain/Containerfile` covers every direct workspace dependency with zero dead crates, and runs `cargo test --offline --locked` for `rust/` and `build/pulsar-build/`.
7. If you also build Raspberry Pi images, rebuild `localhost/pulsar-rust:arm64` from the matching arm64 Fedora digest (`docs/raspberry-pi.md`).

---

## 4. NVIDIA driver breaks and carried patch retirement

### Triaging a failed `driver-check` or held-back NVIDIA nightly

- **Exit 2 (`could not tell`):** Transient mirror or Koji lag (`kernel-devel` or RPM Fusion unreachable). Re-run `./scripts/driver-check.sh` once mirrors settle.
- **Exit 1 (patch failed to apply):** `patches/nvidia-open/<patch>` no longer applies with `-F0` to the new `nvidia-open` release. Check whether NVIDIA merged the fix upstream (retire the patch) or moved surrounding lines (rebase the diff).
- **Exit 1 (compile error):** Kernel API moved ahead of RPM Fusion's `akmod-nvidia-open`. Vanilla keeps shipping automatically (split release) while NVIDIA stays held back until RPM Fusion ships a compatible driver.
- **Phase 4 / Phase 5 failure in `Containerfile.nvidia`:** Check whether RPM Fusion changed `nvidia-kmod` provides, moved `akmod-nvidia-open` repos, or whether `halo`'s `/cert` drifted from `system_files/etc/pki/pulsar/MOK.der`.

### Retiring the last NVIDIA patch (`patches/nvidia-open/series`)

`Containerfile.nvidia` Phase 2b and `driver-check-inner` both treat an empty or comment-only `patches/nvidia-open/series` as a clean no-op:

1. Remove the patch file (`git rm patches/nvidia-open/pr1286-difr-gpfifo-timeout.diff`).
2. Delete its line from `patches/nvidia-open/series` (keep the `series` file itself with its header comment).
3. Verify with `./scripts/driver-check.sh` and `./scripts/check.sh`.

### Retiring `flatpak-fix` in `Containerfile`

`Containerfile`'s `flatpak-fix` stage automatically detects when Fedora's `flatpak` includes upstream commit `ee9f87b05638` (the patch reverse-applies cleanly and logs a reminder while keeping Fedora's stock RPM). Once that triggers:

1. Remove the `flatpak-fix` stage (`Containerfile` lines 130-245), its install block (`COPY --from=flatpak-fix`), and its post-step guard.
2. Remove the matching preservation guard in `Containerfile.nvidia`.
3. Run `./scripts/check.sh`.

---

## 5. Freedesktop MangoHud Flatpak runtime bump

`system_files/usr/share/pulsar/flatpaks.list` pins `org.freedesktop.Platform.VulkanLayer.MangoHud//26.08`. When Flatpak Steam moves to a newer Freedesktop runtime (such as `27.08`), `pulsar doctor mangohud` flags the mismatch:

1. Update the runtime branch in `system_files/usr/share/pulsar/flatpaks.list`.
2. Run `./scripts/check.sh`.
