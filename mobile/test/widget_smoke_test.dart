import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pulsar_agents/models/pulsar_models.dart';
import 'package:pulsar_agents/state/app_state.dart';
import 'package:pulsar_agents/theme/pulsar_theme.dart';
import 'package:pulsar_agents/views/home_screen.dart';
import 'package:pulsar_agents/views/session_detail_screen.dart';

void main() {
  testWidgets('HomeScreen renders Demo sessions, triage pills, and Inbox',
      (tester) async {
    final state = AppState();
    state.selectHost(HostConfig.demo.id);
    await state.refresh();

    await tester.pumpWidget(
      MaterialApp(
        theme: PulsarTheme.build(Brightness.dark),
        home: HomeScreen(
          appState: state,
          onConsumedPairCode: () {},
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Pulsar Agents'), findsOneWidget);
    expect(find.text('Demo machine'), findsOneWidget);
    expect(find.text('1 waiting'), findsOneWidget);
    expect(find.text('1 message'), findsOneWidget);
    expect(find.text('Inbox'), findsOneWidget);
    expect(find.text('Raspberry Pi 4 arm64 image'), findsOneWidget);
    expect(find.text('WCAG contrast audit'), findsOneWidget);
    await tester.scrollUntilVisible(
      find.text('Release notes draft'),
      120,
      scrollable: find.byType(Scrollable).last,
    );
    expect(find.text('Release notes draft'), findsOneWidget);

    state.dispose();
  });

  testWidgets('SessionDetailScreen renders Terminal, Accessory Bar, Changes, and Inbox',
      (tester) async {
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

    // AppBar shows where (machine · project), without duplicating live telemetry
    expect(find.text('Demo machine · pulsar'), findsOneWidget);

    // Compact, non-scrolling Pulsar bottom status bar + accessory bar visible
    expect(find.byKey(const ValueKey('pulsar-terminal-status-bar')), findsOneWidget);
    expect(find.text('Needs you'), findsOneWidget);
    expect(find.text('Opus 4'), findsOneWidget);
    expect(find.text('42%'), findsOneWidget);

    expect(find.text('esc'), findsOneWidget);
    expect(find.text('ctrl'), findsOneWidget);
    expect(find.text('tab'), findsOneWidget);

    // Tapping the compact status bar opens the Session Details sheet
    await tester.tap(find.byKey(const ValueKey('pulsar-terminal-status-bar')));
    await tester.pumpAndSettle();
    expect(find.text('84k / 200k · 42%'), findsOneWidget);
    expect(find.text('Edits without asking'), findsOneWidget);
    expect(find.text('Changes (4)'), findsOneWidget);
    expect(find.text('Inbox (1)'), findsOneWidget);

    // Jump straight to Changes from the details sheet
    await tester.tap(find.text('Changes (4)'));
    await tester.pumpAndSettle();
    expect(find.text('2 files'), findsOneWidget);
    expect(find.text('pair.rs'), findsOneWidget);

    // Switch to Inbox tab
    await tester.tap(find.text('Inbox'));
    await tester.pumpAndSettle();
    expect(find.text('Paste into prompt'), findsOneWidget);

    state.dispose();
  });

  testWidgets('Stopped session shows Continue & Archive card', (tester) async {
    final state = AppState();
    state.selectHost(HostConfig.demo.id);
    await state.refresh();

    await tester.pumpWidget(
      MaterialApp(
        theme: PulsarTheme.build(Brightness.dark),
        home: SessionDetailScreen(
          appState: state,
          host: HostConfig.demo,
          sessionName: 'release-notes',
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Continue session'), findsOneWidget);
    expect(find.text('Archive'), findsOneWidget);

    state.dispose();
  });

  testWidgets('HomeScreen & DiffView render cleanly in Light mode with 1.4x text scale',
      (tester) async {
    final state = AppState();
    state.selectHost(HostConfig.demo.id);
    await state.refresh();

    await tester.pumpWidget(
      MaterialApp(
        theme: PulsarTheme.build(Brightness.light),
        home: MediaQuery(
          data: const MediaQueryData(
            size: Size(390, 844),
            textScaler: TextScaler.linear(1.4),
          ),
          child: HomeScreen(
            appState: state,
            onConsumedPairCode: () {},
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Pulsar Agents'), findsOneWidget);
    expect(find.text('1 waiting'), findsOneWidget);

    state.dispose();
  });

  testWidgets('SessionDetailScreen & TerminalStatusBar fit 390px at 1.4x text scale',
      (tester) async {
    final state = AppState();
    state.selectHost(HostConfig.demo.id);
    await state.refresh();

    await tester.pumpWidget(
      MaterialApp(
        theme: PulsarTheme.build(Brightness.light),
        home: MediaQuery(
          data: const MediaQueryData(
            size: Size(390, 844),
            textScaler: TextScaler.linear(1.4),
          ),
          child: SessionDetailScreen(
            appState: state,
            host: HostConfig.demo,
            sessionName: 'theme-contrast',
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.byKey(const ValueKey('pulsar-terminal-status-bar')), findsOneWidget);
    expect(find.text('Working'), findsOneWidget);
    expect(find.text('Sonnet 4'), findsOneWidget);
    expect(find.text('79%'), findsOneWidget);

    state.dispose();
  });

  testWidgets('Phone Themes bottom sheet fits 390px at 1.4x text scale and switches theme',
      (tester) async {
    final state = AppState();
    state.selectHost(HostConfig.demo.id);
    await state.refresh();

    await tester.pumpWidget(
      ListenableBuilder(
        listenable: state,
        builder: (_, __) => MaterialApp(
          themeMode: state.effectiveThemeMode,
          theme: PulsarTheme.build(Brightness.light, themeId: state.themeId),
          darkTheme: PulsarTheme.build(Brightness.dark, themeId: state.themeId),
          home: MediaQuery(
            data: const MediaQueryData(
              size: Size(390, 844),
              textScaler: TextScaler.linear(1.4),
            ),
            child: HomeScreen(
              appState: state,
              onConsumedPairCode: () {},
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    await tester.tap(find.byKey(const ValueKey('sidebar-theme-button')));
    await tester.pumpAndSettle();

    expect(find.byKey(const ValueKey('pulsar-theme-picker')), findsOneWidget);
    expect(find.byType(Dialog), findsNothing);
    expect(find.text('Themes'), findsOneWidget);

    await tester.tap(find.byKey(const ValueKey('theme-card-pulsar-holo')));
    await tester.pumpAndSettle();
    expect(state.themeId, 'pulsar-holo');

    state.dispose();
  });
}
