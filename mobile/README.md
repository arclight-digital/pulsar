# Pulsar Agents Mobile (iOS and Android)

Flutter app for iPhone, iPad, and Android that connects to Pulsar coding-agent
sessions over SSH. It covers the session list, live terminal, integrated bottom
shell, Changes diff viewer with per-file revert, and Inbox. Full-session
snapshot rollback, Inbox Trash, Preferences, and push notifications are not
implemented yet.

## What it does

- **QR pairing (`pulsar-pair://v1`):** Scan the code shown by
  **Agents -> Preferences -> Phones -> Pair a Phone** (`pulsar machine pair`),
  or open `pulsar-pair://` links from the system camera on iOS and Android.
  Verifies and pins the machine's SSH host key before sending this device's
  Ed25519 public key (stored in iOS Keychain or Android Keystore via
  `flutter_secure_storage`). For a machine added by hand, the app saves the host
  key it sees on the first connection and refuses a different one later.
- **Sidebar and tablet layout:** Push navigation below 760dp, and a 3-pane
  desktop layout on iPad and Android tablets. The tablet sidebar collapses
  between 304dp and a 68dp icon rail, folds project groups, and supports an
  **All machines** view across multiple paired hosts. Above 1024dp the Changes
  and Inbox rail docks resizable beside the live terminal (it closes when the
  window shrinks below 1024dp and never auto-opens on widen). Between 760dp and
  1023dp it opens as a slide-over panel. Starting a session on tablet opens an
  inline launcher card instead of a bottom sheet. Hardware keyboard shortcuts:
  `Cmd/Ctrl+Shift+D` toggles the Changes rail, `Cmd+B` / `Ctrl+Shift+B` toggles
  the compact sidebar, `Cmd+K` / `Ctrl+Shift+K` focuses search, `Cmd+N` /
  `Ctrl+Shift+N` opens the launcher, `Cmd+I` / `Ctrl+Shift+I` opens Inbox,
  `Cmd/Ctrl+\`` toggles the bottom shell, and `Cmd/Ctrl++`/`-`/`0` adjusts text
  size.
- **Terminal (`xterm` + `dartssh2`):**
  - Attaches via `PULSAR_AGENT_VIEW=1` with a per-view `PULSAR_AGENT_VIEW_TAG`.
    On tablets a 6-session LRU terminal pool keeps buffers alive across sidebar
    switches and notifies `pulsar agent sizes --view <tag> hidden|shown` so
    background views do not resize a desktop window.
  - Pairs with Pulsar's bottom status bar (wide single-row telemetry with Shell,
    Changes, and Inbox toggles on tablets, and a compact bar on phones).
  - Supports an optional per-session integrated bottom shell split (`Ctrl+\``)
    backed by a 4-entry shell pool.
  - Ships all 24 Pulsar desktop themes (16 light-and-dark, 7 dark-only, and
    Alucard light-only) with matching 16-color ANSI terminal palettes and
    bundled Isophase Sans and Isophase Mono (static cuts across all weights and
    italics).
  - Uses an invisible shadow IME buffer (`SmartTerminalInput`) so mobile
    autocorrect, suggestions, swipe typing, and dictation stream live into the
    TUI prompt without hiding it (auto-capitalization and smart punctuation
    off), with a one-tap Raw toggle on the accessory bar.
  - **Accessory bar:** Pinned `esc`; scrollable `ctrl`, `alt` (or `⌥` on iOS),
    `tab`, `⇧tab`, Return (`↩`), newline (`alt↩` / `⌥↩`), `^C`/`^D`/`^L`,
    hold-to-repeat arrows, `fn` menu (history scroll, navigation, readline
    shortcuts, F1-F12), Paste, and `Aa` text size; trailing Smart/Raw typing
    toggle and keyboard toggle. Collapses to a slim utility strip on tablets
    when using a hardware keyboard.
- **Changes and Inbox:** Collapsible diff cards on phones and a sticky file
  list over unified diff in the tablet Changes rail, with `All changes` /
  `Last turn` scope, `Wrap lines` / `Unwrap lines` toggle, per-file `Revert`
  (`pulsar agent undo <session> --file <path> --yes`, after the app asks), and
  tap-a-line commenting (`Paste into prompt` or `Send to Inbox`). Messages sent
  from this app use sender name `mobile` and require messaging to be enabled on
  the machine (`pulsar agent messages`).
- **Demo mode:** Off by default. **Try demo mode** on the first screen, or
  **Demo mode** in the options menu, adds a sample machine so you can test the
  interface on a simulator, emulator, or during store review without a Pulsar
  host. Pairing a real machine turns it off.

## Build and run

1. Install Flutter 3.50.3, the version in `.flutter-version` that CI builds with
   (`pubspec.yaml` accepts 3.47 or later with Dart 3.13 or later):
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

## Store releases

Both Android and iOS use the unified app identifier
`digital.arclight.pulsar.agents`.

### Local Android upload keystore

Generate an upload keystore once (keep the `.jks` file and passwords outside
git; `android/.gitignore` excludes `key.properties` and `*.jks`):

```bash
keytool -genkey -v -keystore ~/pulsar-upload.jks \
  -keyalg RSA -keysize 2048 -validity 10000 -alias upload
```

Point `mobile/android/key.properties` at it (or pass `ANDROID_KEYSTORE_PATH`,
`ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, and `ANDROID_KEY_PASSWORD` in
the environment):

```properties
storeFile=/path/to/pulsar-upload.jks
storePassword=...
keyAlias=upload
keyPassword=...
```

Then run `flutter build appbundle --release` for Google Play.

### GitHub Actions release workflow

`.github/workflows/mobile-release.yml` runs on `workflow_dispatch` to build
signed Android `.aab`/`.apk` artifacts on `ubuntu-latest` and archive + upload
iOS builds to TestFlight via Apple cloud signing on `macos-26`.

Repository secrets used by the workflow:

- **Android:** `ANDROID_KEYSTORE_BASE64` (`base64 -w0 pulsar-upload.jks`),
  `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`.
- **iOS / TestFlight:** `APPLE_TEAM_ID` (10-character Team ID), `ASC_KEY_ID`,
  `ASC_ISSUER_ID`, `ASC_KEY_P8` (contents of the App Store Connect API `.p8`
  key with App Manager or Admin role).
