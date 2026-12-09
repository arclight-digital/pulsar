# Pulsar Agents for iOS (Prototype)

A native SwiftUI iOS / iPadOS companion app for connecting remotely to Pulsar
coding-agent sessions over SSH — no custom daemon required on the host.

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

## Ship to TestFlight

1. In Xcode, select **Any iOS Device (arm64)** as the run destination.
2. **Product → Archive** → **Distribute App → App Store Connect → Upload**.
3. In App Store Connect, add yourself to an Internal Testing group — internal
   TestFlight builds skip App Review and stay valid for 90 days.

## Next steps before public release

- Pin SSH host key fingerprints (TOFU) in `KeychainStore` instead of
  `.acceptAnything()` in `SSHPulsarClient`.
- Add optional push notifications (tiny APNs relay triggered by Pulsar's
  turn-end / bell hook) if you want alerts while the app is backgrounded.
- Add app icons and iPhone/iPad screenshots for App Store Connect.
