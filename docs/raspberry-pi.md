# Pulsar on Raspberry Pi 4 (aarch64)

`Containerfile.rpi` builds a stripped-down `linux/arm64` Pulsar desktop on
Fedora Silverblue for an 8 GB Raspberry Pi 4 (recommended with a USB 3 SSD,
such as a DeskPi case).

## What differs from x86 Pulsar

- **Kept:** Fedora Silverblue aarch64 base, `pulsar` CLI, `greenboot`
  automatic rollback, background updates, Pulsar theme engine, `mise`,
  `distrobox`/`toolbox`, `tmux`, `git-lfs`, dev tracing tools, and the full
  coding-agent stack (`claude`, `codex`, `agy`, `opencode`, `pulsar mcp`,
  `pulsar machine`).
- **Removed:** the x86 gaming stack (`steam`, `gamescope`, `gamemode`,
  `mangohud`, `gamescale`, `ntsync`, gaming Flatpaks), NVIDIA/GL watchers,
  `mesa-va-drivers-freeworld`, `scx`, `libvirt`/`qemu-kvm`, and the Secure
  Boot MOK key.
- **Visual effects:** Pulsar's theme extension is enabled, with `glass`,
  `window-glass`, `lighting`, `glow`, `power-on`, and `focus-brackets`
  defaulting to `false` so the Pi 4's V3D GPU stays responsive.

## 1. Build on an Apple Silicon MacBook

An Apple Silicon Mac runs a native `linux/arm64` Linux VM through
`podman machine` (no QEMU emulation):

```bash
brew install podman
podman machine init --cpus 6 --memory 8192 --disk-size 60
podman machine start
```

Pulsar's own programs are Rust, built in a toolchain image
(`rust/toolchain/Containerfile`: Fedora's rust, cargo and packaged crates).
The x86_64 images use the published one, pinned by digest. That pin is an
x86_64 Fedora image, so the Pi needs its own arm64 build of the toolchain
first. Build it with the `FROM` line's digest swapped for the arm64 digest of
the same `quay.io/fedora/fedora` release (`skopeo inspect --raw
docker://quay.io/fedora/fedora:45` lists them):

```bash
podman build --platform linux/arm64 -t localhost/pulsar-rust:arm64 rust/toolchain
```

`Containerfile.rpi` uses `localhost/pulsar-rust:arm64` unless you pass
`--build-arg RUST_TOOLCHAIN=<image>`. Fedora's crate versions must match
`rust/Cargo.lock`, so build the toolchain from the same Fedora snapshot the
x86_64 one used; a newer one fails with "failed to select a version".

Then build `Containerfile.rpi`:

```bash
podman build \
  -f Containerfile.rpi \
  --platform linux/arm64 \
  -t ghcr.io/arclight-digital/pulsar-rpi:latest \
  .
```

Push to `ghcr.io` (or any OCI registry your Pi can reach):

```bash
podman login ghcr.io
podman push ghcr.io/arclight-digital/pulsar-rpi:latest
```

To test over your LAN without pushing to `ghcr.io`, run a throwaway registry on
the Mac (`podman run -d -p 5000:5000 registry:2`), push to
`<mac-ip>:5000/pulsar-rpi:latest`, and pass `--transport containers-storage` or
an insecure-registry entry on the Pi.

## 2. Bootstrap the Pi 4 SSD with Fedora IoT

The quickest way to get Pi 4 firmware, U-Boot, and `bootc` onto your USB SSD
is to flash Fedora IoT's aarch64 raw image, then switch it in place to Pulsar.

On a Fedora machine (for example, your main Pulsar desktop) with the USB SSD
attached:

```bash
# Install the helper in a toolbox if needed, or run on Fedora
sudo arm-image-installer \
  --image=Fedora-IoT-raw-42-*.aarch64.raw.xz \
  --target=rpi4 \
  --media=/dev/sdX \
  --resizefs \
  --addkey=~/.ssh/id_ed25519.pub
```

(Check the SSD's block device with `lsblk` before replacing `/dev/sdX`. Any
recent Fedora IoT aarch64 raw image with `bootc` works as the bootstrap.)
Make sure your Pi 4's EEPROM bootloader is set to boot from USB (recent Pi 4
EEPROMs do this by default).

## 3. Switch to Pulsar

Boot the Pi 4 from the SSD, SSH in (or log in at the console), and switch to
your built image:

```bash
sudo bootc switch ghcr.io/arclight-digital/pulsar-rpi:latest
sudo systemctl reboot
```

On the first online boot after switching, `pulsar-flatpaks.service` installs
the arm64 default Flatpak set (`system_files.rpi/usr/share/pulsar/flatpaks.list`)
in the background.

## 4. Run agents and connect with `pulsar machine`

On the Pi:

```bash
pulsar agent add claude   # or codex, agy, opencode
pulsar doctor
```

From your main Pulsar desktop, register the Pi over SSH so you can dispatch
agent runs and pull branches back:

```bash
pulsar machine add pi4 <user>@<pi-hostname-or-ip>
pulsar machine run pi4 claude --prompt "your task"
```

## Notes to verify on first real boot

- Check `bootupctl status` on the Pi after a `bootc upgrade` to see whether
  `bootupd` manages the Pi 4 U-Boot/firmware partition or leaves it at the
  version flashed by `arm-image-installer`.
- Wi-Fi (`brcmfmac`), HDMI audio, and V3D acceleration (`glxinfo -B` /
  `vulkaninfo`) come from Fedora's aarch64 kernel and `linux-firmware` in the
  Silverblue base. Verify they load without errors on your board.
