# Pulsar Agents for iOS (Prototype)

A native SwiftUI iOS / iPadOS companion app for connecting remotely to Pulsar
coding-agent sessions over SSH, with no custom daemon required on the host.

## What it does

- **Machines & Keychain SSH keys:** Generates an Ed25519 keypair in the iOS
  Keychain and lets you copy the OpenSSH public key line into
  `~/.ssh/authorized_keys` on your Pulsar desktop or Raspberry Pi.
- **Sessions sidebar:** Reads `/usr/bin/pulsar agent sessions --json`, grouped
  by project with live running/waiting/ended indicators and staged-message
  counts.
- **Live terminal:** Embeds [SwiftTerm](https://github.com/migueldeicaza/SwiftTerm)
  over a [Citadel](https://github.com/orlandos-nl/Citadel) SSH PTY attached to
  `/usr/bin/pulsar agent attach <name>`, with a mobile accessory bar (`Esc`,
  `Tab`, `Ctrl+C`, `Ctrl+D`, arrows, paste) and automatic reconnect on
  foreground resume.
- **Diff & review comments:** Parses `/usr/bin/pulsar agent diff <name>` (with
  a *Last turn only* toggle). Tapping any line opens a sheet to send a
  `path:line: comment` message to the session.
- **Inbox & new sessions:** Reads `/usr/bin/pulsar agent inbox --everyone --json`,
  sends messages via `pulsar agent send`, and starts new sessions via
  `pulsar agent run`.
- **Built-in Demo Mode:** Launches with a mock "Demo Pulsar Box" so you can
  preview the UI in Simulator immediately (and give App Review a working path
  without needing a Pulsar host).

## Build & Run on your MacBook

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
   - Select the **PulsarAgents** target → **Signing & Capabilities** → pick
     your Apple Developer Team.
   - Wait a moment for SwiftPM to resolve `Citadel` and `SwiftTerm`.
   - Hit **Run** (`⌘R`) on an iOS Simulator or your iPhone.

## Connect a Pulsar machine

Pair the phone with a QR code. On the machine, open Agents, then
Preferences, then **Pair a phone**, or run `pulsar machine pair` in a
terminal. In the app, tap **Add machine**, then **Scan pairing code**. The
iPhone's Camera opens the app on the code too.

The code works once, for ten minutes. The phone checks the machine's SSH host
key against the one in the code, then sends the public half of its own
Keychain key, so its private key never leaves the phone. After that, the app
refuses to connect to that machine if its host key changes.
`docs/AGENTS-SAFETY.md` has the details.

Pairing needs the machine's SSH server on. Pulsar ships with it off, and Pair
a phone offers to turn it on. In a terminal:

```bash
sudo systemctl enable --now sshd
```

The code lists the machine's LAN address, its `.local` name and its
Tailscale address. The app tries them in that order, so the same pairing
works at home and away.

**Set it up by hand instead** still takes a hostname and user and shows the
phone's public key to copy into `~/.ssh/authorized_keys`. Machines added
that way don't have their host key checked yet.

Each machine gets a chip at the top of the session list; tap one to switch.
The app lists one machine's sessions at a time. Messages sent from the phone
come from a session named `ios`, so they stop when messages between sessions
are off on that machine (`pulsar agent messages`).

## Look

Colors come from the Pulsar desktop theme
(`system_files/usr/share/pulsar/themes/pulsar/theme.toml`), and the terminal
uses that theme's 16 ANSI colors. Text uses Host Grotesk and JetBrains Mono
from `assets/fonts`. On iOS 26 and later, chips, buttons and message cards
use Liquid Glass; earlier versions get a translucent material.

The app icon in `Resources/Assets.xcassets` is the Agents desktop icon
(`digital.arclight.Pulsar.Agents.svg`) redrawn edge to edge, with dark and
tinted variants for the home screen.

## Ship to TestFlight

1. In Xcode, select **Any iOS Device (arm64)** as the run destination.
2. **Product → Archive** → **Distribute App → App Store Connect → Upload**.
3. In App Store Connect, add yourself to an Internal Testing group; internal
   TestFlight builds skip App Review and stay valid for 90 days.

## Next steps before public release

- Pin the host key of a machine added by hand on first connection. Paired
  machines are pinned already.
- Add optional push notifications (tiny APNs relay triggered by Pulsar's
  turn-end / bell hook) if you want alerts while the app is backgrounded.
- Add iPhone and iPad screenshots for App Store Connect.
