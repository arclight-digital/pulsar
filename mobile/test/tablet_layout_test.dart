import 'dart:async';
import 'dart:convert';
import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pulsar_agents/models/pulsar_models.dart';
import 'package:pulsar_agents/ssh/pulsar_client.dart';
import 'package:pulsar_agents/state/app_state.dart';
import 'package:pulsar_agents/state/terminal_pool.dart';
import 'package:pulsar_agents/theme/pulsar_theme.dart';
import 'package:pulsar_agents/views/home_screen.dart';
import 'package:pulsar_agents/views/session_detail_screen.dart';
import 'package:pulsar_agents/views/terminal_view.dart';
import 'package:pulsar_agents/views/toast_host.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:xterm/xterm.dart';

Future<void> _setSurfaceSize(WidgetTester tester, Size size) async {
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1.0;
  addTearDown(() {
    tester.view.resetPhysicalSize();
    tester.view.resetDevicePixelRatio();
  });
}

void main() {
  setUp(() {
    SharedPreferences.setMockInitialValues({});
  });

  group('TerminalPool', () {
    test('reuses live agent bridges and toggles view visibility across switches', () async {
      final client = DemoPulsarClient();
      final pool = TerminalPool(maxAgentEntries: 2, maxShellEntries: 2);

      final a1 = pool.acquireAgent(
        host: HostConfig.demo,
        sessionName: 'rpi-port',
        transport: client,
      );
      expect(pool.agentCount, 1);
      expect(a1.shown, isTrue);

      final b = pool.acquireAgent(
        host: HostConfig.demo,
        sessionName: 'theme-contrast',
        transport: client,
      );
      expect(pool.agentCount, 2);
      expect(a1.shown, isFalse);
      expect(b.shown, isTrue);

      // Returning to rpi-port reuses the exact same bridge & viewTag.
      final a2 = pool.acquireAgent(
        host: HostConfig.demo,
        sessionName: 'rpi-port',
        transport: client,
      );
      expect(identical(a1.bridge, a2.bridge), isTrue);
      expect(a2.viewTag, a1.viewTag);
      expect(a2.shown, isTrue);
      expect(b.shown, isFalse);

      // Verify visibility notifications were sent to the transport.
      expect(client.viewVisibilityLog[a1.viewTag], isTrue);
      expect(client.viewVisibilityLog[b.viewTag], isFalse);

      // Acquiring a 3rd session evicts LRU (`theme-contrast`), keeping `rpi-port`.
      pool.acquireAgent(
        host: HostConfig.demo,
        sessionName: 'release-notes',
        transport: client,
      );
      expect(pool.agentCount, 2);
      expect(pool.peekAgent(HostConfig.demo.id, 'theme-contrast'), isNull);
      expect(pool.peekAgent(HostConfig.demo.id, 'rpi-port'), isNotNull);
      expect(pool.peekAgent(HostConfig.demo.id, 'release-notes'), isNotNull);

      // Per-session shell pool
      final sh1 = pool.acquireShell(
        host: HostConfig.demo,
        sessionName: 'rpi-port',
        directory: '~/projects/pulsar',
        transport: client,
      );
      final sh2 = pool.acquireShell(
        host: HostConfig.demo,
        sessionName: 'rpi-port',
        directory: '~/projects/pulsar',
        transport: client,
      );
      expect(identical(sh1.bridge, sh2.bridge), isTrue);
      expect(pool.shellCount, 1);

      pool.removeSession(HostConfig.demo.id, 'rpi-port');
      expect(pool.peekAgent(HostConfig.demo.id, 'rpi-port'), isNull);
      expect(pool.peekShell(HostConfig.demo.id, 'rpi-port'), isNull);

      pool.dispose();
      client.dispose();
    });
  });

  group('DemoPulsarClient simulator', () {
    test('returns per-session diffs, supports lastTurnOnly, and includes an archived session', () async {
      final client = DemoPulsarClient();

      final sessions = await client.listSessions();
      expect(sessions.where((s) => s.isArchived).map((s) => s.name), contains('shader-v2'));

      final rpiAll = UnifiedDiffParser.parse(
        await client.fetchDiff('rpi-port', lastTurnOnly: false),
      );
      final rpiLast = UnifiedDiffParser.parse(
        await client.fetchDiff('rpi-port', lastTurnOnly: true),
      );
      expect(rpiAll.length, 2);
      expect(rpiLast.length, 1);
      expect(rpiLast.first.fileName, 'pair.rs');

      final contrastAll = UnifiedDiffParser.parse(
        await client.fetchDiff('theme-contrast', lastTurnOnly: false),
      );
      expect(contrastAll.map((f) => f.fileName), containsAll(['palette.rs', 'theme.toml']));

      final notesAll = UnifiedDiffParser.parse(
        await client.fetchDiff('release-notes', lastTurnOnly: false),
      );
      expect(notesAll.map((f) => f.fileName), containsAll(['agents.astro', 'CHANGELOG.md']));

      client.dispose();
    });

    test('handles agent line editing, backspace, review comments, and waiting approval', () async {
      final client = DemoPulsarClient();
      final out = StringBuffer();
      final handle = await client.attachTerminal(
        session: 'rpi-port',
        cols: 100,
        rows: 30,
        onOutput: (bytes) => out.write(utf8.decode(bytes)),
        onClose: () {},
      );
      await Future<void>.delayed(Duration.zero);
      expect(out.toString(), contains('Waiting for your reply'));

      // Type "yex", backspace once, type "s" + enter -> submits "yes"
      handle.send(Uint8List.fromList(utf8.encode('yex')));
      handle.send(Uint8List.fromList([0x7F]));
      handle.send(Uint8List.fromList(utf8.encode('s\r')));
      expect(out.toString(), contains('pulsar-build rootfs'));

      final updated = (await client.listSessions())
          .firstWhere((s) => s.name == 'rpi-port');
      expect(updated.state, SessionState.running);

      // Submit a structured review comment
      handle.send(Uint8List.fromList(
        utf8.encode('rust/pulsar-cli/src/pair.rs:45: check ipv6 brackets\r'),
      ));
      expect(out.toString(), contains('applied review note: "check ipv6 brackets"'));

      await handle.close();
      client.dispose();
    });

    test('runs interactive bottom shell commands reflecting live reverted files', () async {
      final client = DemoPulsarClient();
      final out = StringBuffer();
      final shell = await client.openShell(
        directory: '/var/home/demo/projects/pulsar',
        cols: 100,
        rows: 16,
        onOutput: (bytes) => out.write(utf8.decode(bytes)),
        onClose: () {},
      );
      await Future<void>.delayed(Duration.zero);
      expect(out.toString(), contains('demo@pulsar'));

      shell.send(Uint8List.fromList(utf8.encode('pwd\r')));
      expect(out.toString(), contains('/var/home/demo/projects/pulsar'));

      shell.send(Uint8List.fromList(utf8.encode('git status\r')));
      expect(out.toString(), contains('rust/pulsar-cli/src/pair.rs'));

      await client.revertFile(
        session: 'rpi-port',
        path: 'rust/pulsar-cli/src/pair.rs',
      );
      out.clear();
      shell.send(Uint8List.fromList(utf8.encode('git status\r')));
      expect(out.toString(), isNot(contains('rust/pulsar-cli/src/pair.rs')));

      shell.send(Uint8List.fromList(utf8.encode('pulsar doctor\r')));
      expect(out.toString(), contains('image signature verified'));

      await shell.close();
      client.dispose();
    });
  });

  testWidgets('Landscape tablet (1280x800) shows 3-pane layout, docked rail, and per-file revert',
      (tester) async {
    await _setSurfaceSize(tester, const Size(1280, 800));

    final state = AppState();
    state.selectHost(HostConfig.demo.id);
    await state.refresh();

    await tester.pumpWidget(
      MaterialApp(
        theme: PulsarTheme.build(Brightness.dark),
        builder: (_, child) =>
            PulsarToastHost(appState: state, child: child!),
        home: HomeScreen(appState: state, onConsumedPairCode: () {}),
      ),
    );
    await tester.pumpAndSettle();

    // Select a running session from the sidebar.
    await tester.tap(find.text('Raspberry Pi 4 arm64 image'));
    await tester.pumpAndSettle();

    // Wide desktop status bar shows full telemetry inline.
    expect(find.byKey(const ValueKey('pulsar-terminal-status-bar')), findsOneWidget);
    expect(find.text('84k / 200k · 42%'), findsOneWidget);
    expect(find.text('Edits without asking'), findsOneWidget);
    expect(find.byKey(const ValueKey('status-bar-shell-toggle')), findsOneWidget);
    expect(find.byKey(const ValueKey('status-bar-changes-toggle')), findsOneWidget);

    final bridgeBefore =
        state.terminalPool.peekAgent(HostConfig.demo.id, 'rpi-port')?.bridge;
    expect(bridgeBefore, isNotNull);

    // Rail starts closed; toggling header button docks it beside the live terminal.
    expect(find.byKey(const ValueKey('pulsar-changes-rail-docked')), findsNothing);
    await tester.tap(find.byKey(const ValueKey('header-rail-toggle')));
    await tester.pumpAndSettle();

    expect(find.byKey(const ValueKey('pulsar-changes-rail-docked')), findsOneWidget);
    expect(find.text('pair.rs'), findsAtLeastNWidgets(1));
    expect(find.byKey(const ValueKey('pulsar-terminal-status-bar')), findsOneWidget);

    // Switch rail to Inbox and back to Changes — pooled terminal stays untouched.
    await tester.tap(
      find.descendant(
        of: find.byKey(const ValueKey('pulsar-changes-rail')),
        matching: find.text('Inbox (1)'),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('Paste into prompt'), findsOneWidget);

    await tester.tap(
      find.descendant(
        of: find.byKey(const ValueKey('pulsar-changes-rail')),
        matching: find.text('Changes (4)'),
      ),
    );
    await tester.pumpAndSettle();

    final bridgeAfter =
        state.terminalPool.peekAgent(HostConfig.demo.id, 'rpi-port')?.bridge;
    expect(identical(bridgeBefore, bridgeAfter), isTrue);

    // Per-file Revert with confirmation removes the file from the diff.
    await tester.tap(find.byTooltip('Revert pair.rs').first);
    await tester.pumpAndSettle();
    expect(find.text('Revert pair.rs?'), findsOneWidget);

    await tester.tap(find.widgetWithText(FilledButton, 'Revert'));
    await tester.pumpAndSettle();
    expect(find.text('Reverted pair.rs'), findsOneWidget);
    expect(find.text('pair.rs'), findsNothing);
    expect(
      find.text('zz1-pulsar-theme.gschema.override'),
      findsAtLeastNWidgets(1),
    );

    state.dispose();
  });

  testWidgets('Rail closes when shrinking below 1024dp and never auto-opens on widen',
      (tester) async {
    await _setSurfaceSize(tester, const Size(1280, 800));

    final state = AppState();
    state.selectHost(HostConfig.demo.id);
    await state.refresh();
    state.selectDestination(
      SessionDestination('rpi-port', hostId: HostConfig.demo.id),
    );

    await tester.pumpWidget(
      MaterialApp(
        theme: PulsarTheme.build(Brightness.dark),
        home: HomeScreen(appState: state, onConsumedPairCode: () {}),
      ),
    );
    await tester.pumpAndSettle();

    // Open docked rail at 1280dp.
    await tester.tap(find.byKey(const ValueKey('header-rail-toggle')));
    await tester.pumpAndSettle();
    expect(state.railOpen, isTrue);
    expect(find.byKey(const ValueKey('pulsar-changes-rail-docked')), findsOneWidget);

    // Shrink to 820dp portrait tablet -> open rail closes cleanly.
    tester.view.physicalSize = const Size(820, 1180);
    await tester.pumpAndSettle();
    expect(state.railOpen, isFalse);
    expect(find.byKey(const ValueKey('pulsar-changes-rail')), findsNothing);

    // Manually open at 820dp -> opens as slide-over overlay (not docked).
    await tester.tap(find.byKey(const ValueKey('header-rail-toggle')));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('pulsar-changes-rail-overlay')), findsOneWidget);

    // Close overlay, then widen back to 1280dp -> must NOT auto-open.
    await tester.tap(find.byKey(const ValueKey('pulsar-changes-rail-close')));
    await tester.pumpAndSettle();
    expect(state.railOpen, isFalse);

    tester.view.physicalSize = const Size(1280, 800);
    await tester.pumpAndSettle();
    expect(state.railOpen, isFalse);
    expect(find.byKey(const ValueKey('pulsar-changes-rail')), findsNothing);

    state.dispose();
  });

  testWidgets('Collapsible compact sidebar, foldable project groups, and touch-keys collapse',
      (tester) async {
    await _setSurfaceSize(tester, const Size(1280, 800));

    final state = AppState();
    state.selectHost(HostConfig.demo.id);
    await state.refresh();
    state.selectDestination(
      SessionDestination('rpi-port', hostId: HostConfig.demo.id),
    );

    await tester.pumpWidget(
      MaterialApp(
        theme: PulsarTheme.build(Brightness.dark),
        home: HomeScreen(appState: state, onConsumedPairCode: () {}),
      ),
    );
    await tester.pumpAndSettle();

    // Collapse project group `pulsar`: hides session row, shows waiting badge in header.
    expect(find.text('Raspberry Pi 4 arm64 image'), findsAtLeastNWidgets(1));
    await tester.tap(find.byKey(const ValueKey('project-group-pulsar')));
    await tester.pumpAndSettle();
    expect(
      find.descendant(
        of: find.byKey(const ValueKey('pulsar-full-sidebar')),
        matching: find.text('Raspberry Pi 4 arm64 image'),
      ),
      findsNothing,
    );

    // Re-expand project group.
    await tester.tap(find.byKey(const ValueKey('project-group-pulsar')));
    await tester.pumpAndSettle();
    expect(
      find.descendant(
        of: find.byKey(const ValueKey('pulsar-full-sidebar')),
        matching: find.text('Raspberry Pi 4 arm64 image'),
      ),
      findsOneWidget,
    );

    // Collapse sidebar to 68dp icon rail and expand back.
    await tester.tap(find.byKey(const ValueKey('sidebar-collapse-toggle')));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('pulsar-compact-sidebar')), findsOneWidget);

    await tester.tap(find.byKey(const ValueKey('sidebar-collapse-toggle')));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('pulsar-full-sidebar')), findsOneWidget);

    // Collapse touch keys to slim tablet bar and expand back.
    expect(find.text('ctrl'), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('toggle-touch-keys')));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('tablet-accessory-collapsed')), findsOneWidget);
    expect(find.text('Touch keys'), findsOneWidget);
    expect(find.text('ctrl'), findsNothing);

    await tester.tap(find.byKey(const ValueKey('toggle-touch-keys')));
    await tester.pumpAndSettle();
    expect(find.text('ctrl'), findsOneWidget);

    state.dispose();
  });

  testWidgets('Integrated bottom shell split persists per session', (tester) async {
    await _setSurfaceSize(tester, const Size(1280, 800));

    final state = AppState();
    state.selectHost(HostConfig.demo.id);
    await state.refresh();
    state.selectDestination(
      SessionDestination('rpi-port', hostId: HostConfig.demo.id),
    );

    await tester.pumpWidget(
      MaterialApp(
        theme: PulsarTheme.build(Brightness.dark),
        home: HomeScreen(appState: state, onConsumedPairCode: () {}),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.byKey(const ValueKey('pulsar-shell-split')), findsNothing);
    await tester.tap(find.byKey(const ValueKey('header-shell-toggle')));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('pulsar-shell-split')), findsOneWidget);

    final shellBridge =
        state.terminalPool.peekShell(HostConfig.demo.id, 'rpi-port')?.bridge;
    expect(shellBridge, isNotNull);

    // Switch to another session: shell is not open there.
    await tester.tap(find.text('WCAG contrast audit'));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('pulsar-shell-split')), findsNothing);

    // Return to rpi-port: shell is still open and uses the same pooled bridge.
    await tester.tap(find.text('Raspberry Pi 4 arm64 image'));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('pulsar-shell-split')), findsOneWidget);
    expect(
      identical(
        shellBridge,
        state.terminalPool.peekShell(HostConfig.demo.id, 'rpi-port')?.bridge,
      ),
      isTrue,
    );

    state.dispose();
  });

  testWidgets('Inline tablet launcher creates and opens a new session', (tester) async {
    await _setSurfaceSize(tester, const Size(1280, 800));

    final state = AppState();
    state.selectHost(HostConfig.demo.id);
    await state.refresh();

    await tester.pumpWidget(
      MaterialApp(
        theme: PulsarTheme.build(Brightness.dark),
        home: HomeScreen(appState: state, onConsumedPairCode: () {}),
      ),
    );
    await tester.pumpAndSettle();

    await tester.tap(find.byKey(const ValueKey('sidebar-new-session-button')));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('pulsar-inline-launcher')), findsOneWidget);

    await tester.enterText(
      find.byKey(const ValueKey('launcher-session-name')),
      'tablet-ux',
    );
    await tester.pumpAndSettle();

    await tester.tap(find.byKey(const ValueKey('launcher-start-button')));
    await tester.pumpAndSettle();

    expect(state.destination, isA<SessionDestination>());
    expect((state.destination as SessionDestination).sessionName, 'tablet-ux');
    expect(find.byKey(const ValueKey('pulsar-terminal-status-bar')), findsOneWidget);

    state.dispose();
  });

  testWidgets('All machines unified mode aggregates sessions across hosts', (tester) async {
    await _setSurfaceSize(tester, const Size(1280, 800));

    final state = AppState();
    const secondHost = HostConfig(
      id: 'workstation',
      label: 'Workstation',
      hostname: 'workstation.local',
      username: 'proto',
      isDemo: true,
    );
    state.registerTransport(secondHost, DemoPulsarClient());
    state.selectHost(HostConfig.demo.id);
    await state.refresh();

    await tester.pumpWidget(
      MaterialApp(
        theme: PulsarTheme.build(Brightness.dark),
        home: HomeScreen(appState: state, onConsumedPairCode: () {}),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.byKey(const ValueKey('host-chip-all')), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('host-chip-all')));
    await tester.pumpAndSettle();

    expect(state.allHostsMode, isTrue);
    expect(find.text('pulsar · Demo machine'), findsOneWidget);
    expect(find.text('pulsar · Workstation'), findsOneWidget);

    state.dispose();
  });

  testWidgets('Tablet Pair button opens HostEditorSheet in a centered Dialog',
      (tester) async {
    await _setSurfaceSize(tester, const Size(1280, 800));

    final state = AppState();
    state.selectHost(HostConfig.demo.id);
    await state.refresh();

    await tester.pumpWidget(
      MaterialApp(
        theme: PulsarTheme.build(Brightness.dark),
        home: HomeScreen(appState: state, onConsumedPairCode: () {}),
      ),
    );
    await tester.pumpAndSettle();

    await tester.tap(find.text('Pair'));
    await tester.pumpAndSettle();

    expect(find.byType(Dialog), findsOneWidget);
    expect(find.text('Add machine'), findsOneWidget);

    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(find.byType(Dialog), findsNothing);

    state.dispose();
  });

  testWidgets('Hardware keyboard shortcuts toggle Changes rail, shell, and compact sidebar',
      (tester) async {
    await _setSurfaceSize(tester, const Size(1280, 800));

    final state = AppState();
    state.selectHost(HostConfig.demo.id);
    await state.refresh();
    state.selectDestination(
      SessionDestination('rpi-port', hostId: HostConfig.demo.id),
    );

    await tester.pumpWidget(
      MaterialApp(
        theme: PulsarTheme.build(Brightness.dark),
        home: HomeScreen(appState: state, onConsumedPairCode: () {}),
      ),
    );
    await tester.pumpAndSettle();

    // Details button opens Session Details in a centered Dialog on tablet.
    await tester.tap(find.byKey(const ValueKey('status-bar-details-button')));
    await tester.pumpAndSettle();
    expect(find.byType(Dialog), findsOneWidget);
    await tester.tap(find.byTooltip('Close'));
    await tester.pumpAndSettle();
    expect(find.byType(Dialog), findsNothing);

    // Ctrl+Shift+D toggles Changes rail (no manual tap needed; Focus has autofocus).
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyD);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.pumpAndSettle();
    expect(state.railOpen, isTrue);

    // Ctrl+` toggles bottom shell
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.backquote);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.pumpAndSettle();
    expect(state.isShellOpen(HostConfig.demo.id, 'rpi-port'), isTrue);

    // Ctrl+Shift+B toggles compact sidebar
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyB);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await tester.pumpAndSettle();
    expect(state.sidebarCompact, isTrue);

    state.dispose();
  });

  for (final (label, brightness) in [
    ('Dark', Brightness.dark),
    ('Light', Brightness.light),
  ]) {
    testWidgets('Full 3-pane tablet + shell + rail fits 1280x800 in $label mode at 1.4x text scale',
        (tester) async {
      await _setSurfaceSize(tester, const Size(1280, 800));

      final state = AppState();
      state.selectHost(HostConfig.demo.id);
      await state.refresh();
      state.selectDestination(
        SessionDestination('rpi-port', hostId: HostConfig.demo.id),
      );
      state.setRailOpen(true);
      state.setShellOpen(HostConfig.demo.id, 'rpi-port', true);

      await tester.pumpWidget(
        MaterialApp(
          theme: PulsarTheme.build(brightness),
          home: MediaQuery(
            data: const MediaQueryData(
              size: Size(1280, 800),
              textScaler: TextScaler.linear(1.4),
            ),
            child: HomeScreen(appState: state, onConsumedPairCode: () {}),
          ),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.byKey(const ValueKey('pulsar-full-sidebar')), findsOneWidget);
      expect(find.byKey(const ValueKey('pulsar-terminal-status-bar')), findsOneWidget);
      expect(find.byKey(const ValueKey('pulsar-shell-split')), findsOneWidget);
      expect(find.byKey(const ValueKey('pulsar-changes-rail-docked')), findsOneWidget);

      state.dispose();
    });
  }

  testWidgets('Tablet sidebar header leaves room for full Pulsar Agents title',
      (tester) async {
    await _setSurfaceSize(tester, const Size(1280, 800));

    final state = AppState();
    state.selectHost(HostConfig.demo.id);
    await state.refresh();

    await tester.pumpWidget(
      MaterialApp(
        theme: PulsarTheme.build(Brightness.dark),
        home: HomeScreen(appState: state, onConsumedPairCode: () {}),
      ),
    );
    await tester.pumpAndSettle();

    final titleFinder = find.text('Pulsar Agents');
    expect(titleFinder, findsOneWidget);
    // Three 48dp header buttons inside the 304dp sidebar leave room for the
    // title (Isophase Sans 17px bold needs about 114dp).
    final title = find.ancestor(of: titleFinder, matching: find.byType(FittedBox));
    expect(tester.getSize(title).width, greaterThanOrEqualTo(120));

    state.dispose();
  });

  testWidgets('Demo mode is off by default, toggleable in options menu, and auto-hidden on pairing',
      (tester) async {
    await _setSurfaceSize(tester, const Size(390, 844));

    final state = AppState();
    await state.init();
    expect(state.demoModeEnabled, isFalse);
    expect(state.hosts, isEmpty);

    await tester.pumpWidget(
      MaterialApp(
        theme: PulsarTheme.build(Brightness.dark),
        home: HomeScreen(appState: state, onConsumedPairCode: () {}),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Pair a Pulsar machine'), findsOneWidget);
    expect(find.byKey(const ValueKey('onboarding-demo-button')), findsOneWidget);

    // Enable demo mode from the quiet onboarding button
    await tester.tap(find.byKey(const ValueKey('onboarding-demo-button')));
    await tester.pumpAndSettle();

    expect(state.demoModeEnabled, isTrue);
    expect(find.text('Demo machine'), findsOneWidget);
    expect(find.text('Raspberry Pi 4 arm64 image'), findsOneWidget);

    // Toggle demo mode back off via the header options menu
    await tester.tap(find.byKey(const ValueKey('sidebar-options-menu')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Demo mode'), warnIfMissed: false);
    await tester.pumpAndSettle();

    expect(state.demoModeEnabled, isFalse);
    expect(state.hosts, isEmpty);
    expect(find.text('Pair a Pulsar machine'), findsOneWidget);

    // Re-enable demo mode, then save a real host -> demo mode auto-disables
    await state.setDemoMode(true);
    expect(state.demoModeEnabled, isTrue);
    const realHost = HostConfig(
      id: 'desktop-1',
      label: 'Desktop',
      hostname: '10.0.0.5',
      username: 'proto',
    );
    await state.saveHost(realHost, refreshNow: false);

    expect(state.demoModeEnabled, isFalse);
    expect(state.hosts.map((h) => h.id), ['desktop-1']);

    state.dispose();
  });

  test('TerminalControllerBridge normalizes mobile LF to CR and sends remote scroll + cancel',
      () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final sent = <String>[];
    final bridge = TerminalControllerBridge();
    final transport = _RecordingTerminalTransport(sent);
    await bridge.connect(transport, 'demo');

    // Soft-keyboard LF submits as CR; autocorrect word+LF submits as word+CR.
    bridge.terminal.onOutput?.call('\n');
    bridge.terminal.onOutput?.call('yes\n');
    // Option+Return sends ESC+CR (newline without submitting).
    bridge.toggleAlt();
    bridge.terminal.onOutput?.call('\n');
    // Bracketed paste preserves embedded newlines untouched.
    bridge.terminal.onOutput?.call('\x1B[200~line1\nline2\x1B[201~');

    expect(sent, [
      '\r',
      'yes\r',
      '\x1B\r',
      '\x1B[200~line1\nline2\x1B[201~',
    ]);

    sent.clear();
    // Remote scroll sends SGR wheel + Pulsar tmux wheel key and tracks state.
    bridge.sendRemoteScroll(up: true, lines: 2);
    expect(bridge.scrolledBack, isTrue);
    expect(
      sent.single,
      '\x1B[<64;40;12M\x1B[9001~\x1B[<64;40;12M\x1B[9001~',
    );

    // Typing while scrolled back cancels tmux copy-mode before the keystroke.
    sent.clear();
    bridge.terminal.onOutput?.call('a');
    expect(bridge.scrolledBack, isFalse);
    expect(sent, ['\x1B[9003~', 'a']);

    bridge.dispose();
  });

  testWidgets('Terminal accessory bar has no prompt composer, exposes Return, and toggles keyboard',
      (tester) async {
    await _setSurfaceSize(tester, const Size(430, 932));

    final state = AppState();
    state.selectHost(HostConfig.demo.id);
    await state.refresh();

    await tester.pumpWidget(
      MaterialApp(
        theme: PulsarTheme.build(Brightness.dark),
        home: SessionDetailScreen(
          appState: state,
          host: HostConfig.demo,
          sessionName: 'rpi-port',
        ),
      ),
    );
    await tester.pumpAndSettle();

    // Separate prompt composer button is removed; Return key is present.
    expect(find.byIcon(Icons.chat_bubble_outline), findsNothing);
    expect(find.byKey(const ValueKey('terminal-return-key')), findsOneWidget);

    // Regression: TerminalView must fill the full phone width (StackFit.expand +
    // CrossAxisAlignment.stretch), never collapse to a 1-column centered strip.
    final termFinder = find.byType(TerminalView);
    expect(termFinder, findsOneWidget);
    final termSize = tester.getSize(termFinder);
    expect(termSize.width, 430.0);
    expect(termSize.height, greaterThan(300.0));

    // Touch drag triggers remote scrollback and mounts the Positioned Bottom
    // button cleanly inside Stack without a ParentDataWidget exception.
    final center = tester.getCenter(termFinder);
    final gesture = await tester.startGesture(center);
    await gesture.moveBy(const Offset(0, 80));
    await gesture.up();
    await tester.pumpAndSettle();

    final bottomButton = find.byKey(const ValueKey('terminal-jump-bottom'));
    expect(bottomButton, findsOneWidget);
    await tester.tap(bottomButton);
    await tester.pumpAndSettle();
    expect(bottomButton, findsNothing);

    // Keyboard button toggles open -> closed cleanly.
    final toggle = find.byKey(const ValueKey('terminal-keyboard-toggle'));
    expect(toggle, findsOneWidget);
    expect(find.byIcon(Icons.keyboard_rounded), findsOneWidget);

    await tester.tap(toggle);
    await tester.pumpAndSettle();
    expect(find.byIcon(Icons.keyboard_hide_rounded), findsOneWidget);

    await tester.tap(toggle);
    await tester.pumpAndSettle();
    expect(find.byIcon(Icons.keyboard_rounded), findsOneWidget);

    state.dispose();
  });

  test('TerminalControllerBridge resizes stream if viewport laid out during connect',
      () async {
    final sent = <String>[];
    final attached = <(int, int)>[];
    final resizes = <(int, int)>[];
    final connectGate = Completer<void>();
    final transport = _RecordingTerminalTransport(
      sent,
      attached: attached,
      resizes: resizes,
      connectGate: connectGate.future,
    );
    final bridge = TerminalControllerBridge();

    final connecting = bridge.connect(transport, 'rpi-port');
    await Future<void>.delayed(Duration.zero);
    // Layout resizes the terminal while SSH handshake is still in flight.
    bridge.terminal.resize(46, 38);
    connectGate.complete();
    await connecting;

    expect(attached, [(80, 24)]);
    expect(resizes, [(46, 38)]);
    bridge.dispose();
  });

  testWidgets('Theme picker switches across all 24 themes, pins single-mode brightness, updates terminal, and persists',
      (tester) async {
    await _setSurfaceSize(tester, const Size(1280, 800));

    final state = AppState();
    await state.init();
    await state.setDemoMode(true);
    state.selectDestination(
      SessionDestination('rpi-port', hostId: HostConfig.demo.id),
    );

    await tester.pumpWidget(
      ListenableBuilder(
        listenable: state,
        builder: (_, __) => MaterialApp(
          themeMode: state.effectiveThemeMode,
          theme: PulsarTheme.build(Brightness.light, themeId: state.themeId),
          darkTheme: PulsarTheme.build(Brightness.dark, themeId: state.themeId),
          home: MediaQuery(
            data: const MediaQueryData(
              size: Size(1280, 800),
              textScaler: TextScaler.linear(1.4),
            ),
            child: HomeScreen(appState: state, onConsumedPairCode: () {}),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    // Open the Themes dialog on tablet from the sidebar options menu
    await tester.tap(find.byKey(const ValueKey('sidebar-options-menu')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('sidebar-theme-item')));
    await tester.pumpAndSettle();

    expect(find.byType(Dialog), findsOneWidget);
    expect(find.byKey(const ValueKey('pulsar-theme-picker')), findsOneWidget);
    expect(find.text('Themes'), findsOneWidget);
    expect(find.text('Pulsar · Light'), findsOneWidget);

    // Switch to Dark mode, then back to Light mode
    await tester.tap(find.text('Dark'));
    await tester.pumpAndSettle();
    expect(state.themeMode, ThemeMode.dark);
    expect(state.effectiveThemeMode, ThemeMode.dark);
    expect(find.text('Pulsar · Dark'), findsOneWidget);

    await tester.tap(find.text('Light'));
    await tester.pumpAndSettle();
    expect(state.themeMode, ThemeMode.light);
    expect(state.effectiveThemeMode, ThemeMode.light);
    expect(find.text('Pulsar · Light'), findsOneWidget);

    // Scroll to and tap dark-only Amber: pins effective mode to dark while keeping stored preference
    final pickerScroll = find.descendant(
      of: find.byKey(const ValueKey('pulsar-theme-picker')),
      matching: find.byType(Scrollable),
    );
    await tester.scrollUntilVisible(
      find.byKey(const ValueKey('theme-card-amber')),
      220,
      scrollable: pickerScroll,
    );
    await tester.tap(find.byKey(const ValueKey('theme-card-amber')));
    await tester.pumpAndSettle();

    expect(state.themeId, 'amber');
    expect(state.themeMode, ThemeMode.light);
    expect(state.effectiveThemeMode, ThemeMode.dark);
    expect(find.text('Amber is dark only.'), findsOneWidget);

    // Scroll to and tap light-only Alucard: pins effective mode to light
    await tester.scrollUntilVisible(
      find.byKey(const ValueKey('theme-card-alucard')),
      220,
      scrollable: pickerScroll,
    );
    await tester.tap(find.byKey(const ValueKey('theme-card-alucard')));
    await tester.pumpAndSettle();

    expect(state.themeId, 'alucard');
    expect(state.effectiveThemeMode, ThemeMode.light);
    expect(find.text('Alucard is light only.'), findsOneWidget);

    // Close picker and verify TerminalView adopted Alucard's light terminal theme
    await tester.tap(find.byTooltip('Close'));
    await tester.pumpAndSettle();

    final termWidget = tester.widget<TerminalView>(find.byType(TerminalView).first);
    expect(
      termWidget.theme.background,
      PulsarThemeCatalog.byId('alucard').light!.terminalTheme.background,
    );

    // Fresh AppState restores persisted themeId from SharedPreferences
    final restored = AppState();
    await restored.init();
    expect(restored.themeId, 'alucard');
    expect(restored.themeMode, ThemeMode.light);

    restored.dispose();
    state.dispose();
  });
}

class _RecordingTerminalTransport extends DemoPulsarClient {
  final List<String> sent;
  final List<(int, int)>? attached;
  final List<(int, int)>? resizes;
  final Future<void>? connectGate;
  _RecordingTerminalTransport(
    this.sent, {
    this.attached,
    this.resizes,
    this.connectGate,
  });

  @override
  Future<TerminalStreamHandle> attachTerminal({
    required String session,
    required int cols,
    required int rows,
    String? viewTag,
    required void Function(Uint8List data) onOutput,
    required void Function() onClose,
  }) async {
    attached?.add((cols, rows));
    if (connectGate != null) {
      await connectGate;
    }
    return TerminalStreamHandle(
      send: (bytes) => sent.add(utf8.decode(bytes)),
      resize: (c, r) => resizes?.add((c, r)),
      close: () async {},
    );
  }
}
