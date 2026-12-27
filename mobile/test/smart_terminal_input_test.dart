import 'dart:convert';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:pulsar_agents/models/pulsar_models.dart';
import 'package:pulsar_agents/ssh/pulsar_client.dart';
import 'package:pulsar_agents/state/app_state.dart';
import 'package:pulsar_agents/theme/pulsar_theme.dart';
import 'package:pulsar_agents/views/smart_terminal_input.dart';
import 'package:pulsar_agents/views/terminal_view.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:xterm/xterm.dart';

TextEditingValue _val(
  String text, {
  int? cursor,
  TextRange composing = TextRange.empty,
}) {
  final offset = cursor ?? text.length;
  return TextEditingValue(
    text: text,
    selection: TextSelection.collapsed(offset: offset),
    composing: composing,
  );
}

void main() {
  setUp(() {
    SharedPreferences.setMockInitialValues({});
  });

  group('SmartInputBuffer', () {
    test('streams typing live and applies end-of-line autocorrect in one packet', () {
      final buf = SmartInputBuffer();

      var d = buf.apply(_val('  f'), smartMode: true);
      expect(d.output, 'f');
      expect(d.resyncValue, isNull);

      d = buf.apply(_val('  fix teh'), smartMode: true);
      expect(d.output, 'ix teh');
      expect(d.resyncValue, isNull);

      // iOS/Android autocorrects "teh" -> "the " on Space.
      d = buf.apply(_val('  fix the '), smartMode: true);
      expect(d.output, '\x7F\x7Fhe ');
      expect(d.resyncValue, isNull);
      expect(buf.text, 'fix the ');

      // QuickType suggestion swaps "world" -> "would" without arrow round-trips.
      d = buf.apply(_val('  fix the world'), smartMode: true);
      expect(d.output, 'world');
      d = buf.apply(_val('  fix the would'), smartMode: true);
      expect(d.output, '\x7F\x7F\x7Fuld');
      expect(d.output.contains('\x1B'), isFalse);
      expect(buf.text, 'fix the would');
    });

    test('streams Android Gboard composing text live without interrupting IME', () {
      final buf = SmartInputBuffer();

      var d = buf.apply(
        _val('  t', composing: const TextRange(start: 2, end: 3)),
        smartMode: true,
      );
      expect(d.output, 't');
      expect(d.resyncValue, isNull);

      d = buf.apply(
        _val('  te', composing: const TextRange(start: 2, end: 4)),
        smartMode: true,
      );
      expect(d.output, 'e');
      expect(d.resyncValue, isNull);

      d = buf.apply(
        _val('  teh', composing: const TextRange(start: 2, end: 5)),
        smartMode: true,
      );
      expect(d.output, 'h');
      expect(d.resyncValue, isNull);

      // Space commits autocorrected word and clears composing range.
      d = buf.apply(_val('  the '), smartMode: true);
      expect(d.output, '\x7F\x7Fhe ');
      expect(d.resyncValue, isNull);
    });

    test('counts Unicode emoji graphemes as single DEL steps', () {
      final buf = SmartInputBuffer();
      buf.apply(_val('  hi 🚀'), smartMode: true);

      // Replacing 🚀 (2 UTF-16 code units, 1 grapheme) emits 1 DEL, not 2.
      final d = buf.apply(_val('  hi ✨'), smartMode: true);
      expect(d.output, '\x7F✨');
      expect(buf.text, 'hi ✨');
    });

    test('detects backspace into older TUI text via sentinel without over-deleting word wipes', () {
      final buf = SmartInputBuffer();

      // Empty buffer: backspace consumes 1 sentinel space -> emits 1 DEL + resync.
      var d = buf.apply(_val(' '), smartMode: true);
      expect(d.output, '\x7F');
      expect(d.resyncValue, SmartInputBuffer.initialEditingValue);

      // Coalesced rapid double backspace -> emits 2 DELs + resync.
      d = buf.apply(_val(''), smartMode: true);
      expect(d.output, '\x7F\x7F');
      expect(d.resyncValue, SmartInputBuffer.initialEditingValue);

      // Non-empty buffer wiped all the way to "" by OS word-delete: deletes
      // only the 5 buffered characters, never the 2 sentinel spaces.
      buf.apply(_val('  hello'), smartMode: true);
      d = buf.apply(_val(''), smartMode: true);
      expect(d.output, '\x7F\x7F\x7F\x7F\x7F');
      expect(d.resyncValue, SmartInputBuffer.initialEditingValue);
      expect(buf.text, '');
    });

    test('tracks mid-line cursor drags and mid-line edits with Left/Right arrows', () {
      final buf = SmartInputBuffer();
      buf.apply(_val('  hello world'), smartMode: true);

      // Spacebar drag moves cursor from end (13) back 6 chars to offset 7 ("hello |world").
      var d = buf.apply(_val('  hello world', cursor: 8), smartMode: true);
      expect(d.output, '\x1B[D\x1B[D\x1B[D\x1B[D\x1B[D');
      expect(buf.cursor, 6);

      // Insert "my " at cursor position 6.
      d = buf.apply(_val('  hello my world', cursor: 11), smartMode: true);
      expect(d.output, 'my ');
      expect(buf.text, 'hello my world');
      expect(buf.cursor, 9);

      // Non-collapsed selection update does not move the TUI cursor.
      d = buf.apply(
        const TextEditingValue(
          text: '  hello my world',
          selection: TextSelection(baseOffset: 11, extentOffset: 8),
        ),
        smartMode: true,
      );
      expect(d.output, '');
      expect(buf.cursor, 9);
    });

    test('handles Return with trailing autocorrect and multi-line clipboard pastes', () {
      final buf = SmartInputBuffer();
      buf.apply(_val('  fix teh'), smartMode: true);

      // iOS fixes "teh" -> "the" and inserts "\n" on Return.
      var d = buf.apply(_val('  fix the\n'), smartMode: true);
      expect(d.output, '\x7F\x7Fhe\r');
      expect(d.multiLinePaste, isNull);
      expect(d.resyncValue, SmartInputBuffer.initialEditingValue);
      expect(buf.text, '');

      // Multi-line clipboard chip routes via bracketed paste and resets.
      buf.apply(_val('  note: '), smartMode: true);
      d = buf.apply(_val('  note: line1\nline2'), smartMode: true);
      expect(d.output, '');
      expect(d.multiLinePaste, 'line1\nline2');
      expect(d.resyncValue, SmartInputBuffer.initialEditingValue);
      expect(buf.text, '');
    });

    test('routes sticky Ctrl and Alt chords cleanly and resets buffer', () {
      final buf = SmartInputBuffer();

      var d = buf.apply(_val('  c'), smartMode: true, ctrlArmed: true);
      expect(d.output, 'c');
      expect(d.applyArmedModifiers, isTrue);
      expect(d.resyncValue, SmartInputBuffer.initialEditingValue);

      d = buf.apply(_val('  \n'), smartMode: true, altArmed: true);
      expect(d.output, '\n');
      expect(d.applyArmedModifiers, isTrue);
      expect(d.resyncValue, SmartInputBuffer.initialEditingValue);

      // Option + Backspace on empty buffer -> DEL with alt modifier (ESC DEL).
      d = buf.apply(_val(' '), smartMode: true, altArmed: true);
      expect(d.output, '\x7F');
      expect(d.applyArmedModifiers, isTrue);
      expect(d.resyncValue, SmartInputBuffer.initialEditingValue);
    });

    test('recovers cleanly if an IME strips the leading sentinel', () {
      final buf = SmartInputBuffer();
      buf.apply(_val('  teh'), smartMode: true);

      final d = buf.apply(_val('the '), smartMode: true);
      expect(d.output, '\x7F\x7Fhe ');
      expect(d.resyncValue?.text, '  the ');
      expect(d.resyncValue?.selection, const TextSelection.collapsed(offset: 6));
      expect(buf.text, 'the ');
    });

    test('raw mode emits each edit immediately and resyncs to sentinel', () {
      final buf = SmartInputBuffer();

      var d = buf.apply(_val('  a'), smartMode: false);
      expect(d.output, 'a');
      expect(d.resyncValue, SmartInputBuffer.initialEditingValue);
      expect(buf.text, '');

      d = buf.apply(_val(' '), smartMode: false);
      expect(d.output, '\x7F');
      expect(d.resyncValue, SmartInputBuffer.initialEditingValue);
    });
  });

  group('SmartTerminalInput widget integration', () {
    testWidgets(
      'configures OS autocorrect with auto-cap/smart-punctuation off, streams live edits, resets on bar keys, and toggles Raw mode',
      (tester) async {
        tester.view.physicalSize = const Size(430, 932);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(() {
          tester.view.resetPhysicalSize();
          tester.view.resetDevicePixelRatio();
        });

        final sent = <String>[];
        final transport = _RecordingTransport(sent);
        final state = AppState();
        state.registerTransport(HostConfig.demo, transport);
        await state.refresh();
        final session = state.sessions.first;

        await tester.pumpWidget(
          MaterialApp(
            theme: PulsarTheme.build(Brightness.dark),
            home: Scaffold(
              body: PulsarTerminalPane(
                appState: state,
                host: HostConfig.demo,
                session: session,
                transport: transport,
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();

        // Terminal stays full-width with no duplicate visible text field.
        expect(find.byType(TextField), findsNothing);
        expect(tester.getSize(find.byType(TerminalView)).width, 430.0);

        // Open keyboard via accessory bar toggle.
        await tester.tap(find.byKey(const ValueKey('terminal-keyboard-toggle')));
        await tester.pumpAndSettle();

        expect(tester.testTextInput.isVisible, isTrue);
        final smartCfg = tester.testTextInput.setClientArgs!;
        expect(smartCfg['autocorrect'], isTrue);
        expect(smartCfg['enableSuggestions'], isTrue);
        expect(smartCfg['enableIMEPersonalizedLearning'], isTrue);
        expect(smartCfg['textCapitalization'], 'TextCapitalization.none');
        expect(
          smartCfg['smartDashesType'],
          SmartDashesType.disabled.index.toString(),
        );
        expect(
          smartCfg['smartQuotesType'],
          SmartQuotesType.disabled.index.toString(),
        );
        expect(smartCfg['enableInlinePrediction'], isFalse);

        // Simulate live typing + autocorrect + Return through OS IME.
        tester.testTextInput.updateEditingValue(_val('  fix teh'));
        await tester.pump();
        tester.testTextInput.updateEditingValue(_val('  fix the '));
        await tester.pump();
        tester.testTextInput.updateEditingValue(_val('  fix the bug\n'));
        await tester.pump();

        expect(sent, ['fix teh', '\x7F\x7Fhe ', 'bug\r']);
        // Buffer resynced to sentinel after Return.
        expect(
          tester.testTextInput.editingState?['text'],
          SmartInputBuffer.sentinel,
        );

        // Type partial text, then tap Tab on accessory bar -> resets OS buffer.
        sent.clear();
        tester.testTextInput.updateEditingValue(_val('  /comp'));
        await tester.pump();
        expect(sent, ['/comp']);

        await tester.tap(find.text('tab'));
        await tester.pump();
        expect(sent, ['/comp', '\t']);
        expect(
          tester.testTextInput.editingState?['text'],
          SmartInputBuffer.sentinel,
        );

        // Arm sticky Ctrl and tap 'c' -> sends ETX (0x03) and resets buffer.
        sent.clear();
        await tester.tap(find.text('ctrl'));
        await tester.pump();
        tester.testTextInput.updateEditingValue(_val('  c'));
        await tester.pump();
        expect(sent, ['\x03']);
        expect(
          tester.testTextInput.editingState?['text'],
          SmartInputBuffer.sentinel,
        );

        // Toggle Smart typing OFF -> reattaches OS client in Raw mode.
        expect(state.smartTyping, isTrue);
        await tester.tap(
          find.byKey(const ValueKey('terminal-smart-typing-toggle')),
        );
        await tester.pumpAndSettle();

        expect(state.smartTyping, isFalse);
        final rawCfg = tester.testTextInput.setClientArgs!;
        expect(rawCfg['autocorrect'], isFalse);
        expect(rawCfg['enableSuggestions'], isFalse);
        expect(rawCfg['enableIMEPersonalizedLearning'], isFalse);

        // In Raw mode, each typed character resyncs back to sentinel immediately.
        sent.clear();
        tester.testTextInput.updateEditingValue(_val('  j'));
        await tester.pump();
        expect(sent, ['j']);
        expect(
          tester.testTextInput.editingState?['text'],
          SmartInputBuffer.sentinel,
        );

        // Persisted preference survives a fresh AppState.init().
        final reloaded = AppState();
        await reloaded.init();
        expect(reloaded.smartTyping, isFalse);

        reloaded.dispose();
        state.dispose();
      },
    );
  });
}

class _RecordingTransport extends DemoPulsarClient {
  final List<String> sent;
  _RecordingTransport(this.sent);

  @override
  Future<TerminalStreamHandle> attachTerminal({
    required String session,
    required int cols,
    required int rows,
    String? viewTag,
    required void Function(Uint8List data) onOutput,
    required void Function() onClose,
  }) async {
    return TerminalStreamHandle(
      send: (bytes) => sent.add(utf8.decode(bytes)),
      resize: (_, __) {},
      close: () async {},
    );
  }
}
