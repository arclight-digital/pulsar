import 'dart:async';
import 'dart:convert';
import 'package:dartssh2/dartssh2.dart';
import 'package:flutter/services.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:pulsar_agents/models/pulsar_models.dart';
import 'package:pulsar_agents/ssh/keychain_store.dart';
import 'package:pulsar_agents/ssh/openssh_key.dart';
import 'package:pulsar_agents/ssh/phone_pairing.dart';
import 'package:pulsar_agents/ssh/pulsar_client.dart';
import 'package:pulsar_agents/state/app_state.dart';
import 'package:pulsar_agents/theme/pulsar_theme.dart';
import 'package:pulsar_agents/views/home_screen.dart';
import 'package:pulsar_agents/views/host_editor_sheet.dart';
import 'package:pulsar_agents/views/terminal_view.dart';
import 'package:pulsar_agents/views/toast_host.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// A machine with a round trip to it, a log of attaches, and commands that
/// can be made to fail.
class _FakeMachine extends DemoPulsarClient {
  final Duration lag;
  _FakeMachine({this.lag = Duration.zero});

  final attaches = <String>[];
  final sent = <String>[];
  final closes = <void Function()>[];
  final outputs = <void Function(Uint8List)>[];
  bool down = false;
  Completer<void>? holdList;
  Completer<void>? holdStop;
  Object? failWith;

  @override
  Future<List<PulsarSession>> listSessions() async {
    // As the machine is when asked, not when the answer arrives.
    if (down) throw const PulsarCommandException('no route');
    final now = await super.listSessions();
    await holdList?.future;
    await Future<void>.delayed(lag);
    return now;
  }

  @override
  Future<void> stopSession(String name) async {
    if (failWith != null) throw failWith!;
    await super.stopSession(name);
    await holdStop?.future;
  }

  @override
  Future<String> takeMessage({required String session, required String id}) {
    if (failWith != null) return Future.error(failWith!);
    return super.takeMessage(session: session, id: id);
  }

  @override
  Future<TerminalStreamHandle> attachTerminal({
    required String session,
    required int cols,
    required int rows,
    String? viewTag,
    required void Function(Uint8List data) onOutput,
    required void Function() onClose,
  }) async {
    attaches.add(session);
    closes.add(onClose);
    outputs.add(onOutput);
    return TerminalStreamHandle(
      send: (d) => sent.add(utf8.decode(d)),
      resize: (_, __) {},
      close: () async {},
    );
  }
}

HostConfig _host(String id) =>
    HostConfig(id: id, label: id, hostname: id, username: 'u');

SSHRunResult _result({String out = '', String err = '', int? code = 0}) {
  final o = utf8.encode(out), e = utf8.encode(err);
  return SSHRunResult(
    output: Uint8List.fromList([...o, ...e]),
    stdout: o,
    stderr: e,
    exitCode: code,
    exitSignal: null,
  );
}

Future<void> _pumpApp(WidgetTester tester, AppState state, Size size) async {
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1.0;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(
    MaterialApp(
      theme: PulsarTheme.build(Brightness.dark),
      builder: (_, child) => PulsarToastHost(appState: state, child: child!),
      home: HomeScreen(appState: state, onConsumedPairCode: () {}),
    ),
  );
  await tester.pump(const Duration(milliseconds: 300));
}

Future<void> _pumpFor(WidgetTester tester, Duration d) async {
  for (var t = Duration.zero; t < d; t += const Duration(milliseconds: 100)) {
    await tester.pump(const Duration(milliseconds: 100));
  }
}

void main() {
  setUp(() => SharedPreferences.setMockInitialValues({}));

  group('SSHPulsarClient', () {
    test('revert passes --yes: there is no terminal to ask on', () async {
      final ran = <String>[];
      final client = SSHPulsarClient(
        _host('a'),
        runCommand: (c) async {
          ran.add(c);
          return _result();
        },
      );
      await client.revertFile(session: 'fix', path: "it's here.txt");
      expect(ran, [
        "/usr/bin/pulsar agent undo 'fix' --file 'it'\\''s here.txt' --yes",
      ]);
    });

    test('a failed command throws what the CLI said', () async {
      final client = SSHPulsarClient(
        _host('a'),
        runCommand: (_) async =>
            _result(err: 'pulsar: fix is not running\n', code: 1),
      );
      await expectLater(
        client.sendMessage(to: 'fix', from: 'mobile', text: 'hi'),
        throwsA(
          isA<PulsarCommandException>()
              .having((e) => e.message, 'message', 'fix is not running')
              .having((e) => e.exitCode, 'exitCode', 1),
        ),
      );
      await expectLater(
        client.takeMessage(session: 'fix', id: 'm1-a'),
        throwsA(isA<PulsarCommandException>()),
      );
    });

    test('a connection lost before the exit status is a failure', () async {
      final client = SSHPulsarClient(
        _host('a'),
        runCommand: (_) async => _result(code: null),
      );
      await expectLater(
        client.stopSession('fix'),
        throwsA(isA<PulsarCommandException>()),
      );
    });

    test('warnings on stderr stay out of the JSON', () async {
      final client = SSHPulsarClient(
        _host('a'),
        runCommand: (_) async => _result(
          out: '[{"name":"fix","state":"running"}]',
          err: 'locale: cannot set LC_ALL\n',
        ),
      );
      expect((await client.listSessions()).single.name, 'fix');
    });
  });

  group('Stop on a tablet', () {
    for (final resumed in [false, true]) {
      testWidgets(
          'does not start the agent again (${resumed ? 'continued' : 'running'} session)',
          (tester) async {
        final machine = _FakeMachine(lag: const Duration(milliseconds: 200));
        final state = AppState()..registerTransport(_host('a'), machine);
        state.selectHost('a');
        await tester.pump(const Duration(seconds: 1));
        final name = resumed ? 'release-notes' : 'rpi-port';
        state.selectDestination(SessionDestination(name, hostId: 'a'));
        await _pumpApp(tester, state, const Size(1280, 800));
        if (resumed) {
          expect(machine.attaches, isEmpty);
          await tester.tap(find.textContaining('Continue').first);
          await tester.pump(const Duration(milliseconds: 300));
        }
        expect(machine.attaches, [name]);

        // The terminal's stream ends and a poll from before the stop is still
        // under way when the command answers.
        machine.holdStop = Completer<void>();
        unawaited(state.refresh(silent: true));
        unawaited(state.stopSession(state.findSession(name, hostId: 'a')!));
        await tester.pump();
        machine.closes.single();
        state.showToast('redraw');
        await tester.pump(const Duration(milliseconds: 50));
        machine.holdStop!.complete();
        await _pumpFor(tester, const Duration(seconds: 3));

        expect(machine.attaches, [name]);
        expect(state.findSession(name)!.state, SessionState.ended);
        expect(find.textContaining('Continue'), findsWidgets);

        // Continue still brings it back.
        await tester.tap(find.textContaining('Continue').first);
        await tester.pump(const Duration(milliseconds: 300));
        expect(machine.attaches, [name, name]);

        await tester.pumpWidget(const SizedBox());
        state.dispose();
      });
    }

    testWidgets('a dropped terminal attaches again once the list says it runs',
        (tester) async {
      final machine = _FakeMachine();
      final state = AppState()..registerTransport(_host('a'), machine);
      state.selectHost('a');
      await tester.pump(const Duration(milliseconds: 50));
      state.selectDestination(const SessionDestination('rpi-port', hostId: 'a'));
      await _pumpApp(tester, state, const Size(1280, 800));
      machine.closes.single();
      state.showToast('redraw');
      await tester.pump(const Duration(milliseconds: 50));
      expect(machine.attaches.length, 1);
      unawaited(state.refresh(silent: true));
      await _pumpFor(tester, const Duration(seconds: 3));
      expect(machine.attaches.length, 2);
      await tester.pumpWidget(const SizedBox());
      state.dispose();
    });
  });

  testWidgets('a failed Stop shows on the phone session screen', (tester) async {
    final machine = _FakeMachine()
      ..failWith = const PulsarCommandException('tmux is gone');
    final state = AppState()..registerTransport(_host('a'), machine);
    state.selectHost('a');
    await tester.pump(const Duration(milliseconds: 50));
    await _pumpApp(tester, state, const Size(430, 932));
    await tester.tap(find.text('Raspberry Pi 4 arm64 image').first);
    await _pumpFor(tester, const Duration(seconds: 1));
    unawaited(state.stopSession(state.findSession('rpi-port')!));
    await tester.pump(const Duration(milliseconds: 100));
    expect(
      find.text('Could not stop Raspberry Pi 4 arm64 image: tmux is gone')
          .hitTestable(at: Alignment.center),
      findsNothing, // drawn, but never in the way of a tap
    );
    expect(
      find.text('Could not stop Raspberry Pi 4 arm64 image: tmux is gone'),
      findsOneWidget,
    );
    expect(state.findSession('rpi-port')!.state, SessionState.waiting);
    await _pumpFor(tester, const Duration(seconds: 6));
    await tester.pumpWidget(const SizedBox());
    state.dispose();
  });

  test('a message that could not be taken is not pasted', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final machine = _FakeMachine()
      ..failWith = const PulsarCommandException('no such message');
    final state = AppState()..registerTransport(_host('a'), machine);
    await state.refresh();
    final msg = state.waitingMessages.first;
    expect(await state.takeAndPasteMessage(msg), isFalse);
    expect(state.consumeTerminalPaste(msg.to, hostId: 'a'), isNull);
    expect(state.toastIsError, isTrue);
    state.dispose();
  });

  group('Paste', () {
    test('cannot end bracketed paste or submit', () async {
      final machine = _FakeMachine();
      final bridge = TerminalControllerBridge();
      await bridge.connect(machine, 'rpi-port');
      const hostile = 'hi\nthere\x1B[201~\rrm -rf x\r';
      const safe = '\x1B[200~hi\nthere[201~\nrm -rf x\n\x1B[201~';
      bridge.sendPaste(hostile);
      bridge.sendSmartPaste(hostile);
      bridge.terminal.paste(hostile); // hardware keyboard shortcut
      bridge.sendPaste('a\x9B201~b\r');
      bridge.sendPaste('one\tline');
      expect(machine.sent, [
        safe,
        safe,
        safe,
        '\x1B[200~a201~b\n\x1B[201~',
        'one\tline',
      ]);
      bridge.dispose();
    });
  });

  group('Switching machines', () {
    test('a late answer from the last machine is dropped', () async {
      final slow = _FakeMachine()..holdList = Completer<void>();
      final fast = _FakeMachine();
      final state = AppState()
        ..registerTransport(_host('slow'), slow)
        ..registerTransport(_host('fast'), fast);
      state.selectHost('slow');
      state.selectHost('fast');
      await Future<void>.delayed(const Duration(milliseconds: 50));
      slow.holdList!.complete();
      await Future<void>.delayed(const Duration(milliseconds: 50));
      expect(state.sessions.map((s) => s.hostId).toSet(), {'fast'});
      expect(state.messages.map((m) => m.hostId).toSet(), {'fast'});
      expect(state.isLoading, isFalse);
      state.dispose();
    });

    test('the last machine answering first is dropped too', () async {
      final slow = _FakeMachine()..holdList = Completer<void>();
      final fast = _FakeMachine();
      final state = AppState()
        ..registerTransport(_host('fast'), fast)
        ..registerTransport(_host('slow'), slow);
      state.selectHost('fast');
      state.selectHost('slow');
      await Future<void>.delayed(const Duration(milliseconds: 50));
      expect(state.sessions, isEmpty);
      expect(state.isLoading, isTrue);
      slow.holdList!.complete();
      await Future<void>.delayed(const Duration(milliseconds: 50));
      expect(state.sessions.map((s) => s.hostId).toSet(), {'slow'});
      state.dispose();
    });

    test('one missed answer keeps the open session', () async {
      final a = _FakeMachine(), b = _FakeMachine();
      final state = AppState()
        ..registerTransport(_host('a'), a)
        ..registerTransport(_host('b'), b);
      state.selectAllHosts();
      await state.refresh();
      final count = state.sessions.length;
      state.selectDestination(const SessionDestination('rpi-port', hostId: 'a'));
      a.down = true;
      await state.refresh(silent: true);
      expect(state.destination, isNotNull);
      expect(state.sessions, hasLength(count));
      expect(
        state.connectionStateFor(_host('a')).status,
        HostConnectionStatus.failed,
      );
      // A machine that answers without the session does end it.
      a.down = false;
      await a.archiveSession('rpi-port');
      await a.deleteMessages([]);
      await state.refresh(silent: true);
      expect(state.sessions, hasLength(count - 1));
      state.dispose();
    });

    test('the last machine\'s sessions go at once', () async {
      final a = _FakeMachine();
      final b = _FakeMachine()..holdList = Completer<void>();
      final state = AppState()
        ..registerTransport(_host('a'), a)
        ..registerTransport(_host('b'), b);
      state.selectHost('a');
      await state.refresh();
      expect(state.sessions, isNotEmpty);
      state.selectHost('b');
      expect(state.sessions, isEmpty);
      expect(state.archivedSessions, isEmpty);
      expect(state.messages, isEmpty);
      expect(state.isLoading, isTrue);
      b.holdList!.complete();
      await Future<void>.delayed(const Duration(milliseconds: 50));
      state.dispose();
    });
  });

  group('Terminal stream', () {
    test('a character split across packets stays whole', () async {
      final machine = _FakeMachine();
      final bridge = TerminalControllerBridge();
      await bridge.connect(machine, 'rpi-port');
      for (final byte in utf8.encode('─●é')) {
        machine.outputs.single(Uint8List.fromList([byte]));
      }
      expect(bridge.terminal.buffer.lines[0].getText(), startsWith('─●é'));
      bridge.dispose();
    });

    test('a replaced stream can no longer write or disconnect', () async {
      final machine = _FakeMachine();
      final bridge = TerminalControllerBridge();
      await bridge.connect(machine, 'rpi-port');
      await bridge.connect(machine, 'rpi-port');
      machine.closes.first();
      machine.outputs.first(Uint8List.fromList(utf8.encode('stale')));
      expect(bridge.status, TerminalConnectionStatus.connected);
      expect(bridge.terminal.buffer.lines[0].getText(), isNot(contains('stale')));
      machine.closes.last();
      expect(bridge.status, TerminalConnectionStatus.disconnected);
      bridge.dispose();
    });
  });

  group('A machine whose address changes', () {
    const line =
        'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f';
    final seen = 'ssh-ed25519 ${OpenSSHKeyCodec.sha256Fingerprint(line)}';
    HostConfig at(String id, String address, {String? pinned, String? first}) =>
        HostConfig(
          id: id,
          label: id,
          hostname: address,
          username: 'u',
          hostKey: pinned,
          seenHostKey: first,
        );

    test('the next address starts without waiting for a dead one', () async {
      final extras = <String>[];
      final dead = Completer<String>();
      final got = await SSHPulsarClient.firstReachable<String>(
        ['192.168.1.143', 'talos.local'],
        (a) async => a == 'talos.local' ? a : dead.future,
        headStart: const Duration(milliseconds: 5),
        discard: extras.add,
      ).timeout(const Duration(seconds: 2));
      expect(got, 'talos.local');
      dead.complete('late');
      await Future<void>.delayed(Duration.zero);
      expect(extras, ['late'], reason: 'a second connection must be closed');
    });

    test('an address that answers at once is the only one tried', () async {
      final tried = <String>[];
      await SSHPulsarClient.firstReachable<void>(['a', 'b'], (a) async {
        tried.add(a);
      }, headStart: const Duration(milliseconds: 5));
      await Future<void>.delayed(const Duration(milliseconds: 20));
      expect(tried, ['a']);
    });

    test('the new lease replaces the old one, names stay', () {
      var h = at('talos', '192.168.1.143').copyWith(
        otherAddresses: ['talos.local', '100.64.0.4'],
      );
      for (var i = 0; i < 50; i++) {
        h = h.withAddresses(['192.168.1.$i', 'talos.local'], answered: 'talos.local');
      }
      expect(h.allAddresses, ['192.168.1.49', 'talos.local', '100.64.0.4']);
    });

    test('a typed name or public address is never replaced', () {
      for (final typed in ['box.example.org', '203.0.113.7', '172.32.0.1']) {
        final h = at('x', typed).withAddresses(['10.0.0.2'], answered: '10.0.0.2');
        expect(h.allAddresses, [typed, '10.0.0.2']);
      }
      expect(at('x', '10.0.0.9').withAddresses([], answered: 'y').hostname, '10.0.0.9');
    });

    test('addresses from the machine that are not addresses are dropped', () {
      expect(
        SSHPulsarClient.parseAddresses('["10.0.0.2", "a b", 3, "-x", "t.local"]'),
        ['10.0.0.2', 't.local'],
      );
    });

    test('entries saved twice become one when the app starts', () async {
      SharedPreferences.setMockInitialValues({
        'pulsar.mobile.hosts.v1': jsonEncode([
          at('typed', '192.168.1.143', first: seen).toJson(),
          at('paired', '192.168.1.145', pinned: line).toJson(),
          at('other', '192.168.1.9').toJson(),
          at('unknown', '192.168.1.8').toJson(),
        ]),
      });
      final state = AppState();
      addTearDown(state.dispose);
      unawaited(state.init());
      await Future<void>.delayed(const Duration(milliseconds: 20));
      state.stopPolling();
      expect(state.hosts.map((h) => h.id), ['typed', 'other', 'unknown']);
      expect(state.hosts.first.hostKey, line);
      expect(state.hosts.first.allAddresses, ['192.168.1.145', '192.168.1.143']);
      expect(
        state.savedEntryFor(at('again', '10.1.1.1', pinned: line))?.id,
        'typed',
      );
      final prefs = await SharedPreferences.getInstance();
      expect(jsonDecode(prefs.getString('pulsar.mobile.hosts.v1')!), hasLength(3));
    });

    test('another user on the same machine keeps its own entry', () {
      final a = at('a', '10.0.0.2', pinned: line);
      final merged = AppState.mergeSameMachine([a, a.copyWith(id: 'b', username: 'v')]);
      expect(merged, hasLength(2));
    });

    test('a new address changes the entry and keeps its connection', () async {
      SharedPreferences.setMockInitialValues({});
      final state = AppState();
      addTearDown(state.dispose);
      final machine = _FakeMachine();
      state.registerTransport(at('talos', '192.168.1.143'), machine);
      state.noteAddresses('talos', ['192.168.1.145'], answered: '192.168.1.145');
      expect(state.hosts.single.allAddresses, ['192.168.1.145']);
      expect(state.transportFor(state.hosts.single), same(machine));
    });
  });

  group('Host keys', () {
    test('an address with another key does not stop the next one', () async {
      final tried = <String>[];
      final got = await SSHPulsarClient.firstReachable(['lan', 'tail'], (a) async {
        tried.add(a);
        if (a == 'lan') {
          throw const PairingException(PairingErrorKind.changedHostKey, 'lan');
        }
        return a;
      });
      expect(got, 'tail');
      expect(tried, ['lan', 'tail']);
    });

    test('a wrong key is what gets reported when nothing connects', () async {
      await expectLater(
        SSHPulsarClient.firstReachable<void>(['lan', 'tail'], (a) async {
          if (a == 'lan') {
            throw const PairingException(PairingErrorKind.changedHostKey, 'lan');
          }
          throw StateError('unreachable');
        }),
        throwsA(
          isA<PairingException>()
              .having((e) => e.kind, 'kind', PairingErrorKind.changedHostKey),
        ),
      );
    });

    test('a fingerprint reads as ssh-keygen prints it', () {
      const line = 'ssh-ed25519 SHA256:43CkobU3BAMzuJOicAlf19eSPFBkKH00s3jA4ZExVTk';
      final text = line.split(' ').last;
      expect(
        OpenSSHKeyCodec.fingerprintLine('ssh-ed25519', utf8.encode(text)),
        line,
      );
      expect(
        OpenSSHKeyCodec.fingerprintLine(
          'ssh-ed25519',
          base64Decode('${text.substring(7)}='),
        ),
        line,
      );
    });

    test('the key seen first survives a restart of the app', () {
      final host = _host('a').copyWith(seenHostKey: 'ssh-ed25519 SHA256:x');
      expect(HostConfig.fromJson(host.toJson()).seenHostKey, host.seenHostKey);
    });
  });

  group("This device's SSH key", () {
    test('one that can\'t be read is not replaced without asking', () async {
      FlutterSecureStorage.setMockInitialValues(
        {'pulsar.ssh.ed25519.k': 'not base64!'},
      );
      await expectLater(
        KeychainStore.openSSHPublicKey('k'),
        throwsA(isA<UnreadableKeyException>()),
      );
      await KeychainStore.replaceKeyPair('k');
      final key = await KeychainStore.openSSHPublicKey('k');
      expect(key, startsWith('ssh-ed25519 '));
      expect(await KeychainStore.openSSHPublicKey('k'), key);
    });

    testWidgets('the editor says so and offers a new one', (tester) async {
      FlutterSecureStorage.setMockInitialValues(
        {'pulsar.ssh.ed25519.pulsar-default-ed25519': 'not base64!'},
      );
      final state = AppState();
      await tester.pumpWidget(
        MaterialApp(
          theme: PulsarTheme.build(Brightness.dark),
          home: Scaffold(
            body: HostEditorSheet(
              appState: state,
              asDialog: true,
              existing:
                  _host('a').copyWith(seenHostKey: 'ssh-ed25519 SHA256:x'),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.textContaining('Generating'), findsNothing);
      expect(find.text('ssh-ed25519 SHA256:x'), findsOneWidget);
      await tester.runAsync(() async {
        await tester.tap(find.byKey(const ValueKey('replace-ssh-key')));
        await Future<void>.delayed(const Duration(milliseconds: 300));
      });
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('replace-ssh-key')), findsNothing);
      expect(find.textContaining('ssh-ed25519 AAAA'), findsOneWidget);
      await tester.pumpWidget(const SizedBox());
      state.dispose();
    });
  });

  test('context percentage needs a window from the machine', () {
    final real = SessionUsage.fromJson(
      {'model': 'claude-opus-5-5', 'context': 254955},
    );
    expect(real.contextPercent, isNull);
    expect(real.formattedContext, '255k');
    final told = SessionUsage.fromJson(
      {'model': 'claude-opus-5-5', 'context': 254955, 'window': 1000000},
    );
    expect(told.contextPercent, closeTo(25.5, 0.1));
  });
}
