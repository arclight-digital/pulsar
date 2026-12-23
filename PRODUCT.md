# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

Primary: visitors evaluating the maintainer's work. The one-pager is a
showcase/portfolio piece for Pulsar and Arclight. Secondary: Fedora
Silverblue users who may fork the repo (with their own signing key) or, at
their own risk, run the published images or install from the weekly ISO.
Success is "this person ships polished work"; installs are welcome but
secondary.

## Product Purpose

Pulsar is an immutable Fedora Silverblue image (bootc), made by Arclight
Digital LLC, free to download and MIT licensed. It is built nightly on a
throwaway machine and published to ghcr.io with an SPDX SBOM attached. Nightly
images and weekly installer ISOs are signed with the cosign release key
(`keys/cosign.pub`) and logged in Rekor; installed hosts verify them with
`pulsar verify` rather than enforcing signatures on update. The NVIDIA kernel
module is signed separately with `MOK.der`. The site's job is to present it
well.

## Positioning

**Brand lines (2026-09-29):** the lockup (mark and PULSAR) carries the tagline "Your lighthouse in the sky." everywhere. Where someone may be meeting Pulsar for the first time (the site's hero, share cards, the README) the benefit line follows it: "Linux that's beautiful out of the box and rolls back when something breaks." The descriptor "Stylish · atomic · modern" (2026-09-28, itself replacing "a stylish, atomic, agentic Linux") is retired: an adjective list, with "atomic" as jargon outside Fedora circles. No adjective lists in brand chrome, and copy never leads with "Fedora". "Silverblue+"
and any comparison to other distros are INTERNAL shorthand only and never
appear on the site, in the README or in release notes; the Fedora Silverblue
base is stated plainly where it is a technical fact (install, provenance),
never as the pitch. Four pillars, in this order on the home page:

1. **Make it yours in one command.** Twenty-four themes (sixteen light-and-dark,
   plus eight single-mode: Amber, Dracula, Eclipse, Magnetosphere, Phosphor,
   Poimandres, and Synthwave '84 dark; Alucard light),
   recoloring the whole desktop at once; shipped in the image, exact revert,
   graceful restarts, on by default.
2. **The safest machine to hand to an agent.** AGENTS.md in the image,
   `pulsar agent` (sessions, worktrees, sandbox, guard, inbox, local model),
   `pulsar mcp`, `pulsar machine`, the Agents app, `pulsar checkpoint`,
   `pulsar report`, and GPU containers; the limit (rollback covers the OS, not
   $HOME) is stated on the page.
3. **Games that just work.** gamescale (formerly the lead claim), the gaming
   stack, the Flatpak GPU-driver fix, the default launchers.
4. **It can't rot.** Read-only image, automatic rollback, nightly package
   diff, and the paper trail, with the changelog as the proof.

Other opinionated desktops exist and readers will compare. The site never
names, links or alludes to any of them, and never argues "X but better": it
shows Pulsar on its own terms (signed ISOs, exact revert, a base that cannot
rot, agents that cannot break the OS, a desktop that stays GNOME) and lets
the reader draw the comparison.

Honesty is part of the voice: over-engineered on purpose, MIT-licensed to
fork, and exact about what is and is not protected or signed.

## Operating Context

Site source is in its own repo, arclight-digital/pulsar-site (since
2026-09-28; before that it was `site/` in this repo), as an Astro project.
What it takes from this repo (brand marks, fonts, the wallpaper shaders and
their looks, `docs/*.md`) is named in its `upstream.list`, and
scripts/publish.sh copies those files into its `upstream/` with each
published nightly, so the site never shows a file a night early.
`stage-assets.mjs` (run by `npm run stage`, which `dev` and `build` both
depend on) copies the brand assets into `public/assets`; the wallpaper
shader is compiled into the bundle. Every push to its main is built and
deployed by Cloudflare's git integration (build `npm run build`, output
`dist`) to the assets-only `pulsar-site` Worker. Local preview: `npm run
dev` in that repo. The OS image build is separate and is never triggered
by site edits.

The nightly on the build host commits pulsar-site's
`src/data/changelog.json` and `src/data/manifest.json` (scripts/publish.sh); Astro renders the
changelog, the manifest card and the hero's build chip from them at build
time. Those two files are the only thing that hookup writes. Never edit
them by hand, and never render them anywhere else. The changelog section
renders a derived digest of the diff (`src/data/digest.ts`, rules run
at build time, deterministic); `/changelog.json` still serves the raw diff
untouched. A build somebody started by hand defines nothing: only the
scheduled nightly publishes.

The hero chip is then checked live against the build host: `src/scripts/
beacon.ts` asks buildd's public API at beacon.arclight.digital what the
registry actually holds, so a nightly that ran without a site publish still
shows up. CORS is locked to the site's origin, so the fetch fails on a dev
server by design and the chip keeps the build the page was rendered from.

It also says when the newest nightly built nothing. The base gate in
`scripts/nightly.sh` skips a night when no package in Fedora's base image
has moved, and a skip commits nothing, so the page would otherwise go on
describing the build before it without saying why. The nightly prints `no
build tonight:`, the builder records `"skipped": true` in its sentinel, and
buildd serves it on `/v1/status`; the hero and both changelog sections then
gain one sentence. A success with an empty version is never read as a skip.

Weekly installer ISOs (one per variant, x86_64: Pulsar's own live installer
since 2026-10-04, which boots the image itself, installs it with `bootc
install`, unpacks the pre-bundled core GNOME Flatpaks, and installs the rest
of the default apps before reboot when online; the Anaconda ISO before that,
still buildable with `PULSAR_ISO_KIND=anaconda`) are built from the published
image and uploaded to an R2 bucket behind lighthouse.arclight.digital
(`/pulsar/iso/`). The `-latest` filenames are stable keys rewritten weekly;
dated originals stay untouched. Each ISO ships `.sha256`, `.sha256.sig` and
`.json` sidecars; the signature covers the checksum manifest, not the ISO.
The release key never leaves the signing host; its public half is published
beside the ISOs and committed as `keys/cosign.pub`.

## Capabilities and Constraints

- Astro, static output. Components are ARC UI (`@arclux/arc-ui`, Arclight's
  own Lit web-component library, v4.7.0 as of 2026-09-26), rendered to
  declarative shadow DOM at build time and hydrated on the client, the way
  arcui.dev itself does. This relaxes the earlier zero-client-framework rule
  (user decision, 2026-09-12): the Lit runtime ships. The page must still
  render complete without JavaScript; `src/scripts/` keeps the shader,
  the theme state, the spin easter egg, and the beacon fetch, which is the
  only thing that touches the network.
- Global CSS is the design system only (`src/styles/`: tokens, base, the
  terminal family, which crosses component boundaries). Everything else is a
  scoped `<style>` block in the component it belongs to.
- The hero background is `assets/shaders/pulsar.frag` (the actual OS
  wallpaper shader) in WebGL1; uniforms: u_resolution, u_time, u_theme
  (0 dark / 1 dawn), u_look (0 nebula 1 leak 2 satin 3 holo 4 relief 5 tide
  6 orbit 7 beacon; assets/shaders/looks/looks.json), u_live. The
  CI-rendered nebula still is the CSS ground: the no-WebGL fallback and the
  first paint. Reduced motion renders a still frame.
- The share card (`og.jpg`) is an Astro endpoint rendered at build time with
  Satori from the same fonts and tokens as the page, over the nebula still.
  Nothing about it is hand-maintained.
- Domain (moved 2026-09-26): the site is at getpulsar.dev, attached to
  the Worker in the Cloudflare dashboard; pulsar.arclight.digital 301s to it.
  `SITE` in src/data/site.ts (which `astro.config.mjs` imports) is the
  one place it is written, for canonical, og:url and the sitemap. The GitHub Pages
  deployment is retired. URLs on the page stay relative anyway. The LLC site
  is arclight.build.
- URLs and registry names the page repeats are declared once in
  `src/data/site.ts` (repo, both image refs, beacon, ISO base and
  filenames, cosign public key).
- Target hardware: an Intel Core Ultra 9
  275HX (8 P-cores + 16 E-cores, no SMT), an RTX 5080 Max-Q (Blackwell
  GB203) beside the Arrow Lake iGPU, a 2560×1600 panel, 62 GB RAM. The
  nvidia variant assumes that GPU; the vanilla image assumes nothing. The
  gamescale section's resolution table is that panel's arithmetic.

## Brand Commitments

- Mark: the v2 package in `assets/brand/` (its README.md says which file
  goes where). `svg/pulsar-mark.svg` is color on dark, `-light` color on
  light (deep-violet core), `-mono` ink, `-mono-white` star. The mark is a
  responsive family with one silhouette: the large drawing above 56px, the
  heavier `-small` from 20 to 56px, and a 16px favicon cut with no glow. `svg/pulsar-animated-large.svg` is
  the hero mark, `svg/pulsar-animated.svg` the top bar's; `in-os/` holds the
  GDM logo, Plymouth watermark and app icon, drawn for the OS. All brand art
  is authored; nothing is recolored into a variant.
- Wordmark: PULSAR, Isophase Sans, uppercase. The lockups set it in
  SemiBold (weight 600), 0.24em tracking, as outlines; as live text it is
  Isophase Sans SemiBold.
- Tagline: "Your lighthouse in the sky." (the pulsar-as-cosmic-lighthouse
  metaphor, made personal; replaced "Lighthouses don't drift", which needed
  a decoder ring, which replaced "Fedora with a pulse", retired). Footer
  brandline: "AN IMMUTABLE FEDORA SPIN", with the by-Arclight badge from
  `@arclux/brand` (inlined by hand in `ByArclight.astro`; re-extract on
  version bumps) beside the colophon.
- Palette: ink #0B0E1A, deep #241F3D, cyan #3ECBFF, periwinkle #8FA8FF,
  violet #4B3FD4, star #E9EDF7. Fonts: Isophase Sans (UI and wordmark),
  Arclight's own typeface, and JetBrains Mono (code), both OFL (the license
  file must travel with any font redistribution). The OS's default monospace
  is Isophase Mono (OFL), Arclight's own and the companion to Isophase Sans; JetBrains Mono
  stays installed and stays the code face of the site and the apps. Nimbus Sans (documents) is not redistributed by this repo;
  it comes from urw-base35-nimbus-sans-fonts, installed by the Containerfile.
  Isophase Sans and Isophase Mono are also bound to the generic `sans-serif`
  and `monospace` aliases in fontconfig, so apps that never read the GNOME
  settings still render in brand.
- Voice: dry, technical, confident; no marketing superlatives.

## Evidence on Hand

Everything real: public repo (github.com/arclight-digital/pulsar), cosign-signed
nightly images on ghcr.io with an SPDX SBOM attached and Rekor log entries
(update policy enforcement via `/etc/containers/policy.json` is not enabled
yet), the signed NVIDIA module, the theme harness's screenshots and wallpaper
renders, the measured GPU-container result (307 vs 58 tok/s, one small model),
the nightly changelog and manifest committed by the build host, the weekly
signed ISOs on lighthouse.arclight.digital, the live beacon, and the
shader-rendered wallpaper set. NO testimonials, user counts, or benchmarks
exist. Never fabricate any.

## Product Principles

- Upstream first: Pulsar is built on Silverblue to inherit what Fedora and
  GNOME ship and own only what it has to, never a copy of a tool or library
  that upstream maintains.
- Show the real shader, real commands, real CI, and the real build number.
- Honest scope: personal spin first, fork-me second, install-me third.
- The page and the OS share one source of truth (assets/, the committed
  manifest); nothing is hand-copied into the site, and the page cannot say
  something the registry does not.
- Site changes must stay free: never trigger the OS build pipeline.
