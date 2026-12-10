# Pulsar Agents Mobile (iOS + Android, Flutter)

A single cross-platform Flutter codebase for iOS and Android that connects
remotely to Pulsar coding-agent sessions over SSH — with full parity with the
Pulsar desktop Agents app and native `ios/` v2 UI.

## Features

- **QR pairing (`pulsar-pair://v1`):** Scan the QR code shown by
  **Agents → Preferences → Phones → Pair a Phone** (`pulsar machine pair`)
  using Pulsar's four-corner Focus Brackets viewfinder, or open `pulsar-pair://`
  deep links from the OS Camera on both iOS and Android. Verifies and pins the
  machine's SSH host key before sending this device's Ed25519 public key
  (stored in iOS Keychain / Android Keystore via `flutter_secure_storage`).
- **Triage-first sidebar & adaptive layout:** Master-detail split view on iPad
  and Android tablets, push navigation on phones. Includes the machine strip
  with live connection dots, waiting/messages triage pills, unified **Global
  Inbox**, deterministic SHA-256 **SessionGlyph** avatars (identical to desktop
  Pulsar), context-window meters, search, archived sessions, and 12-second
  foreground polling.
- **Full VT100/xterm-256color terminal (`xterm` + `dartssh2`):**
  - Pulsar's 16 ANSI colors and bundled `JetBrains Mono` / `Host Grotesk`.
  - Android IME `deleteDetection: true` so Gboard backspace works reliably.
  - **Three-zone tactile accessory bar:** leading pinned `Compose` (multi-line
    dictation/autocorrect prompt composer; long-press Send to paste without
    Enter) + `esc`; center scrollable sticky `ctrl` & `⌥` modifiers, `tab`,
    `⇧tab`, `⌥↩`, `^C`/`^D`/`^L`, hold-to-repeat arrows (with `⌥←`/`⌥→`
    word-jump), `fn` + `tmux` scrollback menu, bracketed Paste, and `Aa` font
    size menu; trailing pinned live **Show / Hide Keyboard** toggle.
- **Changes & Inbox:** Collapsible file diff cards with Wrap/Scroll toggle and
  tap-a-line commenting (*Paste to prompt* or *Send to Inbox*), plus Global and
  per-session Inbox with *Paste into prompt* (`pulsar agent inbox --take`).
- **Built-in Demo Mode:** Ships with a mock "Demo Pulsar Box" for immediate
  testing on simulators/emulators and App Store / Play Store review.

## Setup & Build

1. Install Flutter (`>=3.24` / Dart `>=3.5`):
   - **Linux:** `mise use -g flutter` or install from [flutter.dev](https://flutter.dev)
   - **macOS:** `brew install --cask flutter`

2. Fetch dependencies:

   ```bash
   cd mobile
   flutter pub get
   ```

3. Run tests & static analysis:

   ```bash
   flutter analyze
   flutter test
   ```

4. Run on Android (from Linux or macOS):

   ```bash
   flutter run -d android
   # Release APK / App Bundle:
   flutter build apk --release
   flutter build appbundle --release
   ```

5. Run on iOS / TestFlight (from macOS):

   ```bash
   flutter run -d ios
   # Archive for TestFlight:
   flutter build ipa
   ```
