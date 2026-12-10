# Pulsar Agents Mobile (iOS and Android)

Flutter app for iPhone, iPad, and Android that connects to Pulsar coding-agent
sessions over SSH. It covers the session list, live terminal, Changes diff
viewer, and Inbox. Snapshot rollback, Inbox Trash, Preferences, and push
notifications are not implemented yet.

## What it does

- **QR pairing (`pulsar-pair://v1`):** Scan the code shown by
  **Agents -> Preferences -> Phones -> Pair a Phone** (`pulsar machine pair`),
  or open `pulsar-pair://` links from the system camera on iOS and Android.
  Verifies and pins the machine's SSH host key before sending this device's
  Ed25519 public key (stored in iOS Keychain or Android Keystore via
  `flutter_secure_storage`). Machines added by hand do not have their host key
  pinned yet.
- **Sidebar and tablet layout:** Split view on iPad and Android tablets, push
  navigation on phones. Shows a machine switcher with connection status,
  shortcuts to waiting sessions and unread messages, the **Inbox**,
  deterministic session icons matching desktop Agents, context-window meters,
  search, archived sessions, and 12-second polling while in the foreground.
- **Terminal (`xterm` + `dartssh2`):**
  - Attaches via `PULSAR_AGENT_VIEW=1` so tmux's bottom bar stays hidden,
    paired with Pulsar's compact bottom status bar (tap for session details).
  - Uses Pulsar's 16 ANSI colors and bundled Host Grotesk and JetBrains Mono.
  - Sets `deleteDetection: true` so Gboard backspace deletes characters.
  - **Accessory bar:** Leading prompt composer (long-press Send to paste
    without Enter) and `esc`; scrollable `ctrl`, `alt` (or `⌥` on iOS), `tab`,
    `⇧tab`, newline (`alt↩` / `⌥↩`), `^C`/`^D`/`^L`, hold-to-repeat arrows,
    `fn` menu (history scroll, navigation, readline shortcuts, F1-F12), Paste,
    and `Aa` text size; trailing keyboard toggle.
- **Changes and Inbox:** Collapsible diff cards with `All changes` / `Last turn`
  scope, `Wrap lines` / `Unwrap lines` toggle, and tap-a-line commenting
  (`Paste into prompt` or `Send to Inbox`). Messages sent from this app use
  sender name `mobile` and require messaging to be enabled on the machine
  (`pulsar agent messages`).
- **Demo mode:** Starts with a sample machine so you can test the interface on
  a simulator, emulator, or during store review without a Pulsar host.

## Build and run

1. Install Flutter (`>=3.24` / Dart `>=3.5`):
   - **Linux:** `mise use -g flutter` or install from [flutter.dev](https://flutter.dev)
   - **macOS:** `brew install --cask flutter`

2. Fetch dependencies:

   ```bash
   cd mobile
   flutter pub get
   ```

3. Run static analysis and tests:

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
