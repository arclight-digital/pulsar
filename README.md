<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="assets/brand/svg/pulsar-lockup-horizontal-light.svg">
    <img src="assets/brand/svg/pulsar-lockup-horizontal.svg" width="320" alt="Pulsar">
  </picture>
</h1>

<p align="center">
  Your lighthouse in the sky.<br>
  <sub>Linux that's beautiful out of the box and rolls back when something breaks.</sub>
</p>

<p align="center">
  <a href="https://getpulsar.dev">getpulsar.dev</a>
</p>

Pulsar is a desktop Linux built on Fedora Silverblue. A new image is built
every night, your machine downloads it in the background, and you get it
the next time you restart. If an update breaks something, you boot the
previous image.

This repository builds that image. The website, with the downloads and the
user docs, is [getpulsar.dev](https://getpulsar.dev).

## What Pulsar includes

- A theme engine. `pulsar theme set <name>` recolors GNOME Shell, GTK apps,
  the terminal, the editor and the wallpaper together, with 24 themes
  included.
- Glass for GNOME Shell: blur behind menus, notifications and the top bar,
  and translucent app windows.
- A second image, `pulsar-nvidia`, with the nvidia-open driver signed for
  Secure Boot.
- Gaming defaults: Steam, Faugus, Heroic and Bottles as Flatpaks, plus
  `gamescope`, `gamemode`, `mangohud` and
  [gamescale](https://github.com/arclight-digital/gamescale).
- Tools for coding agents: named sessions you can leave running, a sandbox
  that shows an agent one project, and the Agents app.
- The `pulsar` command (`doctor`, `report`, `update`, `rollback`, `verify`,
  `open`, `agent`, `theme`, `machine`), and an installer of its own.

Flathub comes unfiltered.

## Install

The [install guide](https://getpulsar.dev/docs/install) has the ISO and
the Secure Boot steps for NVIDIA. From Silverblue or Kinoite you can switch
in place:

```bash
sudo bootc switch ghcr.io/arclight-digital/pulsar:latest          # any hardware
sudo bootc switch ghcr.io/arclight-digital/pulsar-nvidia:latest   # NVIDIA GPUs that nvidia-open supports
sudo systemctl reboot
```

## Verify an image

Images and ISOs are signed with [`keys/cosign.pub`](keys/cosign.pub), and
each signature is logged in Rekor.

```bash
cosign verify --key https://raw.githubusercontent.com/arclight-digital/pulsar/main/keys/cosign.pub \
  ghcr.io/arclight-digital/pulsar:latest
```

On an installed system, `pulsar verify` checks the booted image. Machines
don't enforce signatures when they update.
[Provenance](https://getpulsar.dev/docs/provenance) covers ISOs and the
SBOM, and [docs/SIGNING.md](docs/SIGNING.md) covers the keys and the signing
host.

## Build it

```bash
./scripts/build.sh --variant vanilla    # builds localhost/pulsar
./scripts/check.sh                      # the checks each nightly runs before it builds
```

The vanilla image needs no secrets. The NVIDIA image needs a signing key
for its kernel module, so use your own.

| Path | What it is |
|---|---|
| `Containerfile`, `Containerfile.nvidia` | The two images |
| `Containerfile.installer` | The live installer ISO |
| `system_files/` | Files laid over the image (`system_files.nvidia/` for NVIDIA only) |
| `rust/` | Pulsar's own programs: the `pulsar` command, the apps, the services, and the build and release tools |
| `scripts/` | Entry points for those tools (`build.sh`, `nightly.sh`, `weekly.sh`, `check.sh`) |
| `assets/` | Source art. The branding in `system_files/` is generated from it. |
| `docs/` | Reference docs and runbooks (`OPERATIONS.md`, `UPGRADING.md`, `SIGNING.md`, `theming.md`; selected files publish at getpulsar.dev/docs) |

## Changing it

Pulsar inherits what Fedora and GNOME ship and owns only what it has to.

- If a tool or library already does the job, use it: the program the image
  ships, or a crate Fedora packages. Don't write a copy.
- Leave an upstream default alone unless you can name the failure it
  causes.
- A carried patch names the upstream change it comes from and the release
  that removes it.

`main` goes out with the next nightly. Run `./scripts/check.sh` before pushing
(it checks shell scripts, Containerfiles, XML/SVG, `cargo test --offline --locked`
across `rust/` and `build/pulsar-build/`, and all repository tests), and enable
the local `main` pre-push hook once per clone with
`git config core.hooksPath scripts/hooks`. Also run the specific thing you
changed:

| What changed | How to run it |
|---|---|
| A Rust program | Build it with the command in [`rust/PORTING.md`](rust/PORTING.md), run the binary, then `cargo test -p <name>` in the same container. |
| A `RUN` step in a Containerfile | `scripts/run-step <Containerfile> <line>` runs that step in the published image. |
| Units, dracut, greenboot, kernel arguments | `scripts/assemble`, then `scripts/boot-check` (expects a local `../infra` checkout of `arclight-infra`, or `--infra DIR`; boots in a VM in about 15 minutes). |
| An app's window | Run it under a headless `mutter` with its own `XDG_RUNTIME_DIR`, so it can't touch your session. |
| The Shell extension | Install it in your own session and look at it. |

The nightly runs `scripts/check.sh` and boots the image before it
publishes. A nightly build that fails either publishes nothing, and machines
stay on the image they have.

Read the comments in `Containerfile.nvidia` before you change it.

## License

MIT, see [LICENSE](LICENSE). The fonts are under the OFL. The NVIDIA
userspace driver is proprietary and is redistributed through RPM Fusion's
packages.
