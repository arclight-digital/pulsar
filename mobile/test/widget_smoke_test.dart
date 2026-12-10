import 'package:flutter/material.dart';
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
    expect(find.text('Demo Pulsar Box'), findsOneWidget);
    expect(find.text('1 waiting'), findsOneWidget);
    expect(find.text('1 message'), findsOneWidget);
    expect(find.text('Inbox'), findsOneWidget);
    expect(find.text('Raspberry Pi 4 aarch64 variant'), findsOneWidget);
    expect(find.text('WCAG contrast audit'), findsOneWidget);
    expect(find.text('26.12.1 release post'), findsOneWidget);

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

    // Terminal + three-zone accessory bar keys visible
    expect(find.text('esc'), findsOneWidget);
    expect(find.text('ctrl'), findsOneWidget);
    expect(find.text('tab'), findsOneWidget);

    // Switch to Changes tab
    await tester.tap(find.text('Changes'));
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
          sessionName: 'site-blog-26-12',
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Continue session'), findsOneWidget);
    expect(find.text('Archive'), findsOneWidget);

    state.dispose();
  });
}
