# Theming

`pulsar theme set <name>` recolors the whole desktop in one step.
`pulsar theme revert` restores stock GNOME. The Pulsar theme is on by
default.

## What ships

| Piece | Where |
|---|---|
| engine (Rust) | `/usr/libexec/pulsar/pulsar-theme`, from `rust/pulsar-theme` (invoked by `pulsar theme ...`) |
| Themes app (libadwaita) | `/usr/libexec/pulsar/pulsar-theme-picker`, from `rust/pulsar-theme-picker`, "Themes" in the app grid |
| 24 themes | `/usr/share/pulsar/themes/<slug>/theme.toml` + `backgrounds/*.jxl` |
| per-target templates | `/usr/share/pulsar/theme/templates/` |
| Shell extension (+ glass and lighting) | `/usr/share/gnome-shell/extensions/pulsar-theme@arclight.digital`, settings schema `org.gnome.shell.extensions.pulsar-theme` |
| image default | `zz1-pulsar-theme.gschema.override`: `enabled-extensions` only |
| first-login units | `pulsar-theme-init.service`, `pulsar-theme-notice.service` (user, `--global`) |
| GTK 3 recoloring | `adw-gtk3-theme` |
| agent skill for making themes | `/usr/share/pulsar/skills/pulsar-theme/SKILL.md`, linked by `pulsar agent add` |

Pulsar ships 24 themes, listed in the order `pulsar theme list` and Themes
display them:

- **Dark and light (16):** Pulsar, Pulsar Holo, Ayu, Catppuccin, Everforest,
  Flexoki, Gruvbox, Kanagawa, Nord, One, Oxocarbon, Redshift, Regolith,
  Rosé Pine, Solarized, Tokyo Night.
- **Dark only (7):** Amber, Dracula, Eclipse, Magnetosphere, Phosphor,
  Poimandres, Synthwave '84.
- **Light only (1):** Alucard (Dracula and Alucard are separate one-variant
  themes, as upstream ships them).

- One-variant themes set Dark or Light Style when chosen and don't change
  when it flips.
- Phosphor and Amber (CRT terminals) pull every ANSI color toward the
  phosphor while keeping its meaning.
- The classic themes (the 18 ported from published palettes) are generated
  by `scripts/build-themes`, from the base16/base24 schemes in
  `assets/themes/imports/` or from the upstream palette where there is no
  faithful base16 port. Its table, in
  `rust/pulsar-theme/src/bin/build-themes.rs`, records each scheme,
  corrected slots (Tokyo Night's base16 "red" is pale blue-white), and the
  contrast fit: text hues shift in OKLab lightness only until they clear WCAG
  AA, with hue and chroma unchanged.
- Pulsar, Pulsar Holo, Eclipse, Magnetosphere, Redshift, Regolith, and
  Christmas are written by hand (Pulsar and Pulsar Holo follow the site's
  DESIGN.md).
- Seasonal and easter-egg themes set `season = "MM-DD..MM-DD"` (inclusive,
  wrapping across New Year when the start is after the end) or `hidden = true`
  in `theme.toml`. Christmas (`season = "12-01..12-31"`) appears in
  `pulsar theme list`, `next`/`prev`, and Themes during December. Outside its
  season, a seasonal or hidden theme stays out of those lists unless currently
  applied; `pulsar theme set <slug>`, `pulsar theme list --all`,
  `pulsar theme audit`, and an exact slug or name search in Themes reach it
  year-round.
- `pulsar theme audit` re-checks all of it. The Containerfile refuses to
  build if any theme fails.

## What one switch writes

Every change stays in the user's config and replaces files atomically via
`rename(2)` in one transaction (fonts and icons are never touched):

- **accent**: the libadwaita accent nearest the theme accent's hue (live
  everywhere, Flatpaks included, via the settings portal). `slate` is used only
  for a gray accent, and `gnome_accent` in `theme.toml` overrides it. A Dark
  Style flip resets it when the other variant's differs. `color-scheme` is
  written only by a one-variant theme or `--variant`.
- **`~/.config/gtk-4.0/gtk.css`**: libadwaita color variables in a marked
  block appended to the user's file, both variants under
  `@media (prefers-color-scheme)`.
- **`~/.config/gtk-3.0/gtk.css`** + `gtk-theme=adw-gtk3[-dark]` for the
  current scheme (GTK 3 has no media queries). On a Dark Style flip the
  extension runs `pulsar-theme follow-scheme` to redo it (open apps update on
  their next window).
- **Ptyxis**: a palette on every profile that follows Dark Style.
- **GtkSourceView**: a light/dark scheme pair that Text Editor uses to recolor
  its window.
- **btop**: a theme for the current scheme, redone by `follow-scheme`.
- **wallpaper**: the theme's light and dark wallpaper pair.
- **Shell**: two stylesheets in `~/.local/state/pulsar-theme/shell/`, layered
  over the stock Shell theme by the extension and swapped on Dark Style.
- **terminal coding agents**, where set up: Claude Code
  (`~/.claude/settings.json` `theme`) and opencode (opencode 2's
  `~/.config/opencode/cli.json` `theme.name`, or 1.x's `tui.json` `theme`)
  draw with the terminal's 16 colors. Antigravity CLI and Codex CLI do by
  default; existing Gemini CLI configs (`~/.gemini/settings.json` `ui.theme`)
  are updated only where that file already exists. Light themes give Claude
  Code and Gemini CLI their own light theme instead (their ANSI light modes use
  color 7, nearly the background). These update on a Dark Style flip, and
  revert removes only that key. `--without agents` skips them.
- **Flatpak override**: a read-only grant on `~/.config/gtk-4.0` and
  `~/.config/gtk-3.0` so Flatpak apps read the same `gtk.css`.
  `--without flatpak` turns it off until `--with flatpak`. Revert removes
  exactly those two entries.
- `follow-scheme` never overwrites a user choice. A btop, agent, or GTK theme
  the user changed after theming stops following, while a full `set`
  overwrites it. First login keeps an agent theme the user already picked.
- Dotfiles symlinked within the home folder (stow, chezmoi) are written
  through on set and revert. Links outside home (Nix store, shared files)
  are skipped with a note. Files keep their permissions.

## Revert

The first time the engine touches a file or key, the original goes into
`~/.local/state/pulsar-theme/baseline/`. On revert:

- Engine-only files (palettes, schemes, the btop theme, and the Shell sheets)
  are restored byte for byte, or removed if new.
- Shared files keep every user line, including later edits. Only the engine's
  entries are removed (the `gtk.css` block, the two `btop.conf` keys, the Text
  Editor key, and the two Flatpak entries).
- dconf keys return to their original value unless the user changed them since.
- Ptyxis profiles stay, with only their palette key reset.

Keys that showed the image default get GNOME's upstream defaults (from the
schema XML, not Fedora's or Pulsar's overrides). The extension is removed
from `enabled-extensions`, while other extensions stay. `revert --to image`
resets to the image defaults. `tests/theme-gate` checks the round trip.

## First login

- `zz1-pulsar-theme.gschema.override` only enables the extension. Theme
  colors aren't image defaults (they would reach accounts `init` leaves alone).
  `init` writes them into a fresh account's dconf before the Shell starts.
- `pulsar-theme-init.service` runs `pulsar-theme init` once per account,
  before the Shell. A fresh account gets the full theme, plus Themes on
  Super+T if unused. An account with its own look (`gtk.css`, accent,
  wallpaper, GTK or Shell theme, terminal palette, editor scheme, or btop
  theme) is left alone.
- `init` writes `~/.local/state/pulsar-theme/init.json` (the unit's
  condition), so it runs once. A killed run leaves `init.pending`, and the
  next login finishes it without mistaking engine values for the user's.
  `revert` writes it too, so a reverted account is never re-themed.
- `pulsar-theme-notice.service` shows a one-time welcome notification after
  the Shell starts, then deletes the queued notice.
- Existing accounts get this once, on the first login after the update. GDM
  greeter accounts are skipped because `init`, the notice service, and Welcome
  to Pulsar check `pulsar-theme login-account`.

## Open apps

GTK reads `gtk.css` at startup. After a switch the engine lists open GTK apps
and offers Restart / Later / Don't ask again (a dialog in Themes, a
terminal prompt, or a one-line note). Restart activates each app's
`app.quit` (Ctrl+Q), so unsaved work gets its save dialog. Nothing is killed,
and only apps that exited are relaunched. Don't ask again sets
`restart-prompt = off` in `~/.config/pulsar/theme.conf`
(`pulsar theme config restart-prompt on` undoes it).

## Wallpapers

Pulsar has eight shader looks, one `.glsl` file each in
`assets/shaders/looks/`. `looks.json` lists them in `u_look` order, and the
folder also holds `shared.glsl` (used by every look) and `warp.glsl` (an
alternative that doesn't ship). Every classic theme ships two looks rendered in
its palette from `assets/shaders/theme.frag`, dark and light, for `bg-next`.
The site's hero can show any of the eight in any theme:

- `nebula`: a warped noise field with stars in its dark parts and thin glowing
  lines along its contours, over a faint grid of circuit traces. It was
  called `silk` until 2026-09-29. A render table that still says `look = "silk"`
  renders it, and the old wallpaper paths (`pulsar-silk-*.png`,
  `backgrounds/silk-*.jxl`) stay as links.
- `leak`: smooth beams of light whose edges split into color, with rays and
  specks of dust in them.
- `satin`: a pile of satin cloth with a sheen along its folds.
- `holo`: holographic foil in three columns of color, with rainbow fringes.
- `relief`: the contour lines of a topographic map, lit by one moving light.
- `tide`: the light patterns on the floor of a pool, each line split a little
  into color.
- `orbit`: the dark edge of a ringed planet, lit from behind by a low sun.
- `beacon`: a pulsar's two beams sweeping through dust.

Holiday and easter-egg themes use a second shader set under
`assets/shaders/holiday/` (`holiday.frag` and `holiday/looks.json`: `bough`,
`tinsel`, and `hearth`), selected with `set = "holiday"` in
`[[wallpaper.render]]`. Keeping this set separate from `assets/shaders/looks/`
leaves the brand wallpapers and the site's `--uniforms` export unchanged.

A look a theme has no render table for takes its colors and light
direction from the theme's primary table. Light variants draw the looks in
low contrast, as white highlights and slight darkening on the light ground.
Highlights roll off through a soft knee below the theme's highlight color.
There is no scanline raster because it moirés when GNOME scales. `glow`,
`signal`, `web`, and `grain` tune each render (the phosphor themes run
stronger). The brand wallpapers and the site's live hero sky both use
`assets/shaders/pulsar.frag`, which is written GLSL 1.20-style. The wallpaper
renderer compiles it under a `#version 330` preamble, and the site runs it live
in WebGL 1.

`scripts/build.sh` renders PNGs on the builder, and the Containerfile converts
them to JPEG XL at q99. Measured on Phosphor's Nebula, q99 is about 1.2 MB
against a 3.7 MB PNG. q97 kept about 60% of the film grain in the dark
gradients (which also acts as dither), so they banded; q99 keeps about 90%.
Both shaders end with a ±1-step triangular dither. A `--no-wallpapers` build
ships none, and every theme falls back to the brand pair.

`docs/theming/wallpapers-before.jpg` and `wallpapers-after.jpg` are contact
sheets (regenerate with `scripts/render-theme-wallpapers --sheet`). These two
were drawn by the Python renderer. The Rust one draws text in a built-in 5x7
bitmap font and rounds corners with a plain inside test, so a regenerated
sheet's tiles are the same but its labels, clock, card corners, and pills
differ.

`scripts/render-theme-wallpapers` and `scripts/build-themes` run
`rust/pulsar-theme`'s `render-theme-wallpapers` and `build-themes`, which call
the theme engine's library directly. The first run builds them with podman
in the toolchain image the Containerfile pins (`scripts/release-programs`),
and later runs reuse that build until something under `rust/` changes.
`PULSAR_RUST_BIN` names a folder of built programs to run instead. A render
needs libEGL and Mesa (llvmpipe is enough). `--uniforms` needs neither.

## Glass and light

Each Shell extension effect is a setting in the Extensions app and on the
Appearance page of Pulsar Settings (opened from the gear icon in Themes, schema
`org.gnome.shell.extensions.pulsar-theme`), where Reset restores the defaults.
All are on by default except `glass-off-gaming`.

| Key | What it does |
|---|---|
| `glass` | Menus, the top bar, OSDs, and notification banners go translucent over a live blur of what's beneath, with a soft drop shadow. The dash gets the light and shadow without blur. |
| `glass-tint` | A slider from clear (0) to fully tinted (1), default 0.5: how far the color of what's behind pulls the glass's color, from twice the default pull at 0 to none at 1 (the theme's color alone). Every blur takes it at once. |
| `window-glass` | Sets GTK 4, GTK 3, and Ptyxis window grounds to 80% opacity over a live blur drawn by the extension (unless you set your own Ptyxis `opacity`). Details below. Needs `glass`. |
| `lighting` | The button that opened a menu glows, and the menu's edge is brighter on the side facing that button, with a little light spilling past it. OSDs are lit from the bottom, banners from the top. Low battery warms the edge (orange), and critical battery or a critical banner turns it red. Phosphor, Amber, and Synthwave '84 (`shell_glow` in `theme.toml`) also add a glow to the clock and headings. |
| `power-on` | A surface's rim traces out from the light as it appears (instant with animations off). Needs `lighting`. |
| `glow` | Accent-filled controls glow softly (checked quick toggles, today in the calendar, default buttons, switches, checkboxes, active workspace, slider fills), scaled by element size and softer on light schemes. In newly opened apps: suggested buttons, switches, checks, and radios (GTK 4 and GTK 3), plus scale fills and progress bars (GTK 4 only). Elements inside list cells and disabled controls do not glow. |
| `focus-brackets` | Four corner brackets follow the keyboard-focused control beside the stock focus ring (not for pointer hover). |
| `glass-off-gaming` | Suspends the Shell's glass and lighting while GameMode has an active client (open glass windows keep their blur). |
| `glass-off-power-saver` | Suspends the Shell's glass and lighting in Power Saver mode (open glass windows keep their blur). |

Window glass details (`window-glass`):

- Sidebars, views, and flat title bars paint nothing over the 80% window
  ground, so a window reads as one level. Raised title bars (such as Image
  Viewer's), plain header bars, and tab, search, and action bars stay solid in
  the header color. Cards go a step lighter with a hairline edge, and
  fullscreen windows stay solid.
- Popovers use 50% opacity and floating dialogs use 80% in the popover color.
  On GTK 4.22 and later, in-window sheets, alert dialogs, and toasts also use
  backdrop blur (`sheet_glass`); on older GTK 4 they stay opaque.
- GTK 3 apps that draw their own window (Firefox, Chromium, Electron apps, and
  Steam's web views) get no blur and are unchanged. Sublime Text gets the blur
  because its menu bar is GTK's and shows the ground.
- The GTK half applies to apps opened after a change, while the terminal
  changes live. Open windows keep their blur until closed if `window-glass` is
  switched off.

Implementation notes:

- High contrast turns every effect off. On the lock screen, `glass` puts a
  blurred ground over the wallpaper, and the other effects stay off.
- `window-glass` and `glow` have engine halves (`window_glass()`,
  `glow_on()`). Flipping them makes the extension run
  `pulsar-theme window-glass`, which rewrites the GTK and terminal halves.
- The Shell sheet's `.pulsar-glass`, `.pulsar-lit`, and `.pulsar-glow` blocks
  (glow from `gnome-shell-glow.css`, appended to each scheme's sheet) key off
  classes the extension puts on the UI group.
- The blur takes a half-size copy of the pixels beneath a surface, patches it
  with each frame's redraws, runs a dual-filter (Kawase) pyramid, and draws it
  through a full-resolution rounded mask. The blur actor is placed beside each
  menu rather than inside it, because GNOME paints menus through an offscreen
  buffer (see `glass.js`). Glass window surfaces stay at opacity 254 so Mutter
  still paints what is beneath their opaque parts.
- The theme gate's account has every effect off (they move the pixels it
  measures).

## When GNOME changes

The Shell stylesheet and the extension's `glass.js` are built on GNOME Shell
internals. The theme gate (`tests/theme-gate`) checks every selector against the new Shell's
stock stylesheet and every theme in a real headless Shell (see its README).
The Containerfile refuses to build when the extension doesn't declare the
image's Shell major. `shell-version` is bumped only after the gate passes.
