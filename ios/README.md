# Pulsar Agents for iOS

SwiftUI app for iPhone and iPad that connects to Pulsar coding-agent sessions
using the `pulsar` CLI over SSH. It covers the session list, live terminal,
Changes diff viewer, and Inbox. Snapshot rollback, Inbox Trash, Preferences,
and push notifications are not implemented yet.

## What it does

- **QR pairing and SSH keys:** Scans the pairing code shown by
  **Agents -> Preferences -> Phones -> Pair a Phone** (`pulsar machine pair`),
  or opens `pulsar-pair://` links from the system camera. Verifies and pins the
  machine's SSH host key before sending this device's Keychain Ed25519 public
  key. Also supports manual hostname and public-key setup.
- **Sessions sidebar:** Reads `/usr/bin/pulsar agent sessions --json`, grouped
  by project with `Working`, `Your turn`, `Needs you`, and `Stopped` states,
  deterministic session icons matching desktop Agents, context-window meters,
  and waiting-message counts.
- **Live terminal:** Embeds [SwiftTerm](https://github.com/migueldeicaza/SwiftTerm)
  over a [Citadel](https://github.com/orlandos-nl/Citadel) SSH PTY attached
  with `PULSAR_AGENT_VIEW=1` so tmux's bottom bar stays hidden. Pairs with
  Pulsar's compact bottom status bar (tap for session details), a prompt
  composer, sticky `ctrl` and `⌥` modifiers, hold-to-repeat arrows, `fn` menu
  (history scroll, navigation, readline shortcuts, F1-F12), Paste, `Aa` text
  size, and automatic reconnect on foreground resume.
- **Changes and review comments:** Parses `/usr/bin/pulsar agent diff <name>`
  with `All changes` / `Last turn` scope and `Wrap lines` / `Unwrap lines`.
  Tapping a line lets you send a `path:line: comment` to Inbox or paste it into
  the agent prompt.
- **Inbox and new sessions:** Reads `/usr/bin/pulsar agent inbox --everyone --json`,
  pastes waiting messages with `pulsar agent inbox --take`, sends messages via
  `pulsar agent send`, and starts new sessions via `pulsar agent run`.
- **Demo mode:** Starts with a sample machine so you can test the interface in
  Simulator or during App Review without a Pulsar host.

## Build and run on macOS

1. Install [XcodeGen](https://github.com/yonaskolb/XcodeGen) if you don't have it:

   ```bash
   brew install xcodegen
   ```

2. Generate the Xcode project and open it:

   ```bash
   cd ios
   xcodegen generate
   open PulsarAgents.xcodeproj
   ```

3. In Xcode:
   - Select the **PulsarAgents** target -> **Signing & Capabilities** -> pick
     your Apple Developer Team.
   - Wait for SwiftPM to resolve `Citadel` and `SwiftTerm`.
   - Press **Run** (`⌘R`) to launch on a simulator or device.

## Connect a Pulsar machine

Pair your device with a QR code. On the machine, open
**Agents -> Preferences -> Phones -> Pair a Phone**, or run
`pulsar machine pair` in a terminal. In the app, tap **Pair**, then
**Scan pairing code**. The system camera opens the app on the code too.

The code works once, for ten minutes. The app checks the machine's SSH host key
against the one in the code, then sends the public half of its own Keychain
key, so its private key never leaves the device. After that, the app refuses to
connect to that machine if its host key changes. `docs/AGENTS-SAFETY.md` has
the details.

Pairing needs the machine's SSH server on. Pulsar ships with it off, and Pair a
Phone offers to turn it on. In a terminal:

```bash
sudo systemctl enable --now sshd
```

The code lists the machine's LAN address, its `.local` name, and its Tailscale
address. The app tries them in that order, so the same pairing works at home
and away.

**Set it up by hand instead** takes a hostname and user and shows the device's
public key to copy into `~/.ssh/authorized_keys`. Machines added that way do
not have their host key pinned yet.

Each machine gets a chip at the top of the session list; tap one to switch. The
app lists one machine's sessions at a time. Messages sent from this app use
sender name `ios`, so they stop when messages between sessions are off on that
machine (`pulsar agent messages`).

## Look

Colors come from the Pulsar desktop theme
(`system_files/usr/share/pulsar/themes/pulsar/theme.toml`), and the terminal
uses that theme's 16 ANSI colors. Text uses Isophase Sans and JetBrains Mono
from `assets/fonts`. On iOS 26 and later, chips, buttons, and message cards use
Liquid Glass; earlier versions get a translucent material.

The app icon in `Resources/Assets.xcassets` is the Agents desktop icon
(`digital.arclight.Pulsar.Agents.svg`) redrawn edge to edge, with dark and
tinted variants for the home screen.

## Ship to TestFlight

1. In Xcode, select **Any iOS Device (arm64)** as the run destination.
2. **Product -> Archive** -> **Distribute App -> App Store Connect -> Upload**.
3. In App Store Connect, add yourself to an Internal Testing group. Internal
   TestFlight builds skip App Review and expire after 90 days.

## Next steps before public release

- Pin the host key of a machine added by hand on first connection. Paired
  machines are pinned already.
- Add optional push notifications (an APNs relay triggered by Pulsar's turn-end
  or bell hook) if you want alerts while the app is backgrounded.
- Add iPhone and iPad screenshots for App Store Connect.
