# Theme gate

The one part of the theme engine that a GNOME upgrade can break is the Shell
stylesheet: `pulsar-theme@arclight.digital` layers a color-only sheet over
the stock Shell theme, and the selectors it targets are Shell internals. The
extension API (`St.Theme.load_stylesheet`) is stable, while
`.quick-toggle:checked` is not. Everything else the engine writes is a
documented interface (libadwaita color variables, Ptyxis palettes,
GtkSourceView schemes, btop themes, gsettings keys).

`gate` (`rust/theme-gate`) answers "does every theme still render as specified on this
image's GNOME?" with an exit code:

```
rust/target/release/gate                                   # :latest
rust/target/release/gate localhost/pulsar:45               # a local build
```

Build `rust/theme-gate` in the pinned toolchain first (`rust/PORTING.md`
has the command). Run `gate` from inside the checkout.

It builds `Containerfile` FROM the given image (adding the apps it
screenshots, and the fixture apps the scenarios start: `gate-notes`,
`gate-popover`, `gate-game`, `gate-sheets`, `gate-fakegdm` and
`gate-fakeppd`, from `rust/theme-gate`, built in the toolchain the
checkout's Containerfile pins and put in `/usr/libexec/theme-gate/`; the
checkout is the build's context), runs a headless gnome-shell on private buses with a scratch
account, and runs `scenario gate`, then `glass` and `leaks` (below), each
in a Shell of its own. Screenshots, `gate-report.json`, `glass-report.json`,
`leaks-report.json` and each run's Shell log (`<scenario>-shell.log`) land in
`.preview/theme-gate/` (`GATE_OUT`). It needs rootless podman and about
fifteen minutes. `GATE_IMAGE` names the container it builds (default
`localhost/pulsar-theme-gate:latest`), so gates against two images can run
side by side.

Every scenario that writes a report also reads the Shell's log: a
`pulsar-theme:` warning or any `JS ERROR` fails it. glass.js catches its own
errors and only warns, so that a broken glass never takes a Shell menu down
with it; without this a glass that threw on every menu would still pass.
Known-harmless lines go in `SHELL_LOG_ALLOW`, each with its reason.

The gate's own account has the effects off (the palette probes sample raw
pixels, and blur and light would move every one); `glass` turns them on.

## When it runs

- **Every nightly, warn-only** (not wired yet): the result is published as an
  artifact beside the build log and never blocks publishing. Drift shows up
  as a red report the same night.
- **Hard gate on a GNOME major change**: the nightly that first carries a
  new Shell major refuses to publish until this passes. The Containerfile
  already refuses to build when the extension's `shell-version` does not
  declare the image's Shell; bump it only after this gate passes on the new
  Shell.

## The other scenarios

`run` (beside `gate`) runs any of them against an already-built gate container:

- `firstlogin`: a fresh account gets the Pulsar theme and the picker
  shortcut from `pulsar-theme init`, `pulsar theme revert` gives stock GNOME,
  and an account with its own `gtk.css` and accent is left alone.
- `restart`: the graceful restart. Clean apps restart in the new palette;
  an app holding unsaved text keeps its own "Save changes?" dialog up and is
  not relaunched. `gate-notes` is that app.
- `picker`: screenshots the picker and its restart dialog.
- `glass`: glass, light, Glow and power-on on, two virtual monitors, at
  scale 1 and 1.25. For Quick Settings, a desktop menu on the second
  monitor, the OSD on each monitor, a banner, the dash, two GTK4 windows
  (one per monitor) and a GTK popover (`gate-popover`), it reads the
  glass's own actors and the host's through Eval: the glass exists, its
  mirrors stand right beside the host at exactly its place and size, share
  its opacity and show while it shows, and the blur and light are centered
  on the styled box and cover it. It reads glass.js's internals by name
  (`GLASS_PROBE`); a rename fails it loudly. `glass-report.json` has every
  rectangle. Then a stand-in game (`gate-game`, redrawing every
  frame): window glass beneath it is off while it is fullscreen or
  borderless and monitor-sized, and Quick Settings over it blurs once and
  holds (counted in fresh blurs per frame drawn). Last, the two switches
  that take the glass off: a GameMode client (a private `gamemoded`) and
  Power Saver (`gate-fakeppd` on the stand-in system bus), each off
  and back, and twenty Power Saver flips that must leave no actor behind.
- `switchers`: the glass on surfaces that come and go while their popup
  stays, which the menu, dialog and switcher hooks never see: Alt+Tab's
  window thumbnails (Ptyxis with two windows) and the "not responding"
  dialog (a Dialog of its own, not a ModalDialog). Each is probed like
  `glass`'s surfaces and screenshotted, and the thumbnails' glass must go
  when the list does. The sheet clears every `.switcher-list` and
  `.modal-dialog`, so a surface glass.js misses is a bare one.
  `switchers-report.json` lands in `GATE_OUT`.
- `overview-glass`: a window's glass in the overview frosts what is beneath
  its PREVIEW. The wallpaper is red at the sides and green in a middle band;
  a Ptyxis window is over the red and its preview is over the green. Read
  through the glass, the desktop must come out red (so the check can tell)
  and the preview green; it came out red while the blur placed itself by
  the window's own stage position instead of the clone's.
- `glass-picks`: glass never comes first under the pointer. Not being
  reactive keeps clicks off it, but the Shell also asks for the topmost
  actor at any reactivity (`Clutter.PickMode.ALL`) to find a drag's drop
  target, Alt+Tab's hovered item and the panel button a menu moves to.
  Over each dash icon, Alt+Tab item, the clock's last row (under the
  panel's hairline) and a bracketed dash icon, the pick must reach that
  actor. The light over the dash came first, so nothing dragged onto the
  dash reached it and the favorites could not be reordered.
- `a11y`: accessibility checks on the live desktop. Toggles High Contrast
  (`org.gnome.desktop.a11y.interface/high-contrast`) on and off to verify the
  extension unloads custom Shell sheets, removes `pulsar-glass`/`pulsar-lit`/
  `pulsar-glow`, yields GTK 4 and GTK 3 styling, and restores everything when
  switched back off. Measures real pixel WCAG contrast (4.5:1 normal text,
  3.0:1 large text and icons) across Quick Settings and the Date Menu on lit
  glass for `pulsar`, `everforest`, and `solarized` (or named themes). Toggles
  `enable-animations` off to verify `Glass.powerOn` turns off, power-on traces
  snap to 1, and `FocusBrackets` covers toggles and sliders without easing.
  `a11y-report.json` lands in `GATE_OUT`.
- `leaks`: stock showing through, found by what does not move. Every
  visible Shell widget on eleven surfaces (the desktop menu, the date menu,
  quick settings and a submenu, the app grid and an icon's menu, the run
  dialog, an OSD, a banner, the screenshot UI, the on-screen keyboard) is
  read in every state it can take (hover,
  focus, active, checked, selected, insensitive) under Gruvbox light and
  Nord dark: background, border, and the text color its labels and icons
  actually inherit. A color identical under two unrelated themes did not
  come from the theme. It also forces every quick toggle checked and fails
  unless each resolves to the theme's accent, so a leak fix can never cost
  an accent-filled state. A surface it cannot read fails it (its colors went
  unchecked) unless `LEAKS_UNREADABLE` names it with a reason.
  `leaks-report.json` lands in `GATE_OUT`. `run leaks --contrast` also
  fails on text at rest below 4.5:1 against the grounds beneath it (text on
  glass has no fixed ground and is counted, not judged). It is off in
  `gate` until the templates' known low-contrast texts are fixed: the
  overview search entry's hint, an app folder's name entry, a search
  result's description (Gruvbox light) and the input method's candidate
  numbers.

## Stock-gray leaks without a Shell

`stock-states` (`rust/theme-gate`) is the static half, and
`rust/pulsar-tests/tests/theme.rs` runs it (`PULSAR_STOCK_STATES`; this
commit's build is the Containerfile's test-tools stage) wherever GNOME Shell's
gresource is present (a toolbox reads the host's; `PULSAR_STOCK_GRESOURCE`
names another). It reads the template from the checkout in `PULSAR_CHECKOUT`,
or the current folder.
Stock paints its controls in fixed grays chosen for its own gray menus. Every
stock selector that paints one and that the theme's Shell sheet does not
restate shows as a gray slab on a themed surface: either a control the sheet
never names, or a state of one it does, since `.button:active:hover` beats
the sheet's `.button:active` whatever the load order.

    stock-states check    # every such selector the sheet leaves to stock
    stock-states emit     # the restatements, for the block in gnome-shell.css

The block opens the sheet so every hand-written rule wins a tie with it.
Families in its source map each selector onto the sheet's own washes; a
selector no family claims is an error, and anything left stock on purpose
(Looking Glass, the login and lock screens, the screenshot UI, the
on-screen keyboard) is listed in `ALLOW` with its reason. It sees
backgrounds only; text that stock fixes to one scheme is the `leaks`
scan's job.

`rust/theme-gate`'s `systemd-run` binary (installed at `/out/bin/systemd-run`
in the gate container) exists because the container has no user manager and
Ptyxis wraps every shell in `systemd-run --user --scope`.
