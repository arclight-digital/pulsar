import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';
import 'package:collection/collection.dart';
import 'package:dartssh2/dartssh2.dart';
import '../models/pulsar_models.dart';
import 'keychain_store.dart';
import 'openssh_key.dart';
import 'phone_pairing.dart';

/// Live handle to an attached remote PTY stream.
class TerminalStreamHandle {
  final void Function(Uint8List data) _send;
  final void Function(int cols, int rows) _resize;
  final Future<void> Function() _close;

  TerminalStreamHandle({
    required this._send,
    required this._resize,
    required this._close,
  });

  void send(Uint8List data) => _send(data);
  void resize(int cols, int rows) => _resize(cols, rows);
  Future<void> close() => _close();
}

abstract class PulsarTransport {
  Future<List<PulsarSession>> listSessions();
  Future<String> fetchDiff(String session, {required bool lastTurnOnly});
  Future<List<PulsarMessage>> listInbox();
  Future<void> sendMessage({
    required String to,
    required String from,
    required String text,
    String? replyTo,
  });
  Future<void> markMessagesRead(List<String> ids, {required bool read});
  Future<void> deleteMessages(List<String> ids);
  Future<String> takeMessage({required String session, required String id});
  Future<void> startSession({
    required String agent,
    required String name,
    required String directory,
    required bool worktree,
    required bool sandbox,
  });
  Future<void> stopSession(String name);
  Future<void> archiveSession(String name);
  Future<void> unarchiveSession(String name);
  Future<void> renameSession(String name, String title);
  Future<void> revertFile({required String session, required String path});
  Future<void> setViewVisibility({required String viewTag, required bool shown});
  Future<TerminalStreamHandle> attachTerminal({
    required String session,
    required int cols,
    required int rows,
    String? viewTag,
    required void Function(Uint8List data) onOutput,
    required void Function() onClose,
  });
  Future<TerminalStreamHandle> openShell({
    required String directory,
    required int cols,
    required int rows,
    required void Function(Uint8List data) onOutput,
    required void Function() onClose,
  });
  void dispose();
}

/// A remote `pulsar` command that failed, with what it said on stderr.
class PulsarCommandException implements Exception {
  final String message;
  final int? exitCode;

  const PulsarCommandException(this.message, {this.exitCode});

  @override
  String toString() => message;
}

// MARK: - Real SSH Client (`dartssh2`)

class SSHPulsarClient implements PulsarTransport {
  final HostConfig host;
  SSHClient? _client;
  Future<SSHClient>? _connecting;
  Timer? _livenessTimer;
  bool _disposed = false;

  /// Told the fingerprint of a machine added by hand, on the first connection
  /// that gets in.
  final void Function(String fingerprint)? onHostKeySeen;
  String? _seenHostKey;

  /// Told where the machine says it can be reached now, and the address it
  /// just answered at, after each connection.
  final void Function(List<String> now, String answered)? onAddresses;

  /// Where to look for it. Kept current while connected, for the next time.
  List<String> addresses;

  /// How often to ask the machine for a sign of life, and how long to wait for
  /// it. Without this a connection whose network went away looks connected
  /// until TCP gives up, many minutes later: dartssh2's own keepalive waits
  /// for its answer forever.
  final Duration livenessInterval;
  final Duration livenessTimeout;

  /// For a command that hangs on a machine that does answer.
  static const _commandTimeout = Duration(minutes: 2);

  /// Replaces the SSH connection for one-shot commands in tests.
  final Future<SSHRunResult> Function(String command)? _runOverride;

  SSHPulsarClient(
    this.host, {
    this.onHostKeySeen,
    this.onAddresses,
    this.livenessInterval = const Duration(seconds: 10),
    this.livenessTimeout = const Duration(seconds: 20),
    Future<SSHRunResult> Function(String command)? runCommand,
  })  : _runOverride = runCommand,
        addresses = host.allAddresses,
        _seenHostKey = host.seenHostKey;

  Future<SSHClient> _ensureConnected() async {
    final existing = _client;
    if (existing != null && !existing.isClosed) {
      return existing;
    }
    if (_connecting != null) {
      return _connecting!;
    }
    final future = _connectFresh();
    _connecting = future.then((c) => c.$1);
    _connecting!.ignore();
    try {
      final (connected, address) = await future;
      if (_disposed) {
        connected.close();
        throw const PulsarCommandException('The connection was closed.');
      }
      _client = connected;
      _watchLiveness(connected);
      unawaited(_askAddresses(connected, address));
      return connected;
    } finally {
      _connecting = null;
    }
  }

  /// An older Pulsar has no such command, and then the saved ones stay.
  Future<void> _askAddresses(SSHClient client, String answered) async {
    try {
      final result = await client
          .runWithResult('/usr/bin/pulsar --json machine addresses')
          .timeout(_commandTimeout);
      if (result.exitCode != 0 || _disposed) return;
      final now = parseAddresses(utf8.decode(result.stdout));
      if (now.isNotEmpty) onAddresses?.call(now, answered);
    } catch (_) {
      // The connection itself reports its own failures.
    }
  }

  static List<String> parseAddresses(String json) => (jsonDecode(json) as List)
      .whereType<String>()
      .where((a) => RegExp(r'^[A-Za-z0-9][A-Za-z0-9.:-]*$').hasMatch(a))
      .toList();

  void _watchLiveness(SSHClient client) {
    _livenessTimer?.cancel();
    var waiting = false;
    _livenessTimer = Timer.periodic(livenessInterval, (timer) async {
      if (client.isClosed) {
        timer.cancel();
        return;
      }
      if (waiting) return;
      waiting = true;
      try {
        await client.ping().timeout(livenessTimeout);
      } catch (_) {
        // Ends its terminals and commands too, so they show as disconnected.
        client.close();
      } finally {
        waiting = false;
      }
    });
  }

  /// Connects to the first of [addresses] that answers as this machine. An
  /// address with a different host key is some other device's (a LAN address
  /// on another network), so the next one still gets its turn. The next one
  /// starts when one fails or after [headStart]: an address nobody has
  /// anymore says nothing until it times out. A second connection that gets
  /// in after the first goes to [discard].
  static Future<T> firstReachable<T>(
    List<String> addresses,
    Future<T> Function(String address) connect, {
    Duration headStart = const Duration(milliseconds: 500),
    void Function(T extra)? discard,
  }) {
    final done = Completer<T>();
    Object? wrongKey;
    Object? lastError;
    Timer? timer;
    var next = 0;
    var pending = 0;

    late void Function() startNext;
    Future<void> attempt(String address) async {
      pending += 1;
      try {
        final got = await connect(address);
        if (done.isCompleted) {
          discard?.call(got);
        } else {
          timer?.cancel();
          done.complete(got);
        }
        return;
      } on PairingException catch (e) {
        wrongKey ??= e;
      } catch (e) {
        lastError = e;
      } finally {
        pending -= 1;
      }
      startNext();
    }

    startNext = () {
      timer?.cancel();
      if (done.isCompleted) return;
      if (next < addresses.length) {
        unawaited(attempt(addresses[next++]));
        if (next < addresses.length) timer = Timer(headStart, startNext);
      } else if (pending == 0) {
        done.completeError(
          wrongKey ??
              lastError ??
              const PairingException(PairingErrorKind.unreachable),
        );
      }
    };
    startNext();
    return done.future;
  }

  Future<(SSHClient, String)> _connectFresh() async {
    final identities = await KeychainStore.sshIdentities(host.keyId);
    final addresses = this.addresses;
    return firstReachable(addresses, discard: (extra) => extra.$1.close(),
        (address) async {
      var hostKeyMismatch = false;
      String? presented;
      SSHClient? candidate;
      try {
        final socket = await SSHSocket.connect(
          address,
          host.port,
          timeout: Duration(seconds: addresses.length > 1 ? 6 : 20),
        );
        candidate = SSHClient(
          socket,
          username: host.username,
          identities: identities,
          keepAliveInterval: null,
          onVerifyHostKey: (type, fingerprint) {
            final pinned = host.hostKey;
            final bool ok;
            if (pinned != null && pinned.isNotEmpty) {
              ok = OpenSSHKeyCodec.verifyHostKey(
                pinnedOpenSSHLine: pinned,
                serverType: type,
                serverFingerprint: fingerprint,
              );
            } else {
              // Added by hand: the first key seen is the one to expect.
              presented = OpenSSHKeyCodec.fingerprintLine(type, fingerprint);
              ok = _seenHostKey == null || _seenHostKey == presented;
            }
            if (!ok) hostKeyMismatch = true;
            return ok;
          },
        );
        await candidate.authenticated.timeout(const Duration(seconds: 12));
      } catch (_) {
        candidate?.close();
        if (hostKeyMismatch) {
          throw PairingException(PairingErrorKind.changedHostKey, address);
        }
        rethrow;
      }
      if (presented != null && _seenHostKey == null) {
        _seenHostKey = presented;
        if (!_disposed) onHostKeySeen?.call(presented!);
      }
      return (candidate, address);
    });
  }

  Future<String> _exec(String command) async {
    final run = _runOverride;
    final pending = run != null
        ? run(command)
        : (await _ensureConnected()).runWithResult(command);
    final SSHRunResult result;
    try {
      result = await pending.timeout(_commandTimeout);
    } on TimeoutException {
      throw const PulsarCommandException(
        'The command got no answer in 2 minutes.',
      );
    } on SSHStateError {
      throw PulsarCommandException('Lost the connection to ${host.label}.');
    }
    // `SSHClient.run` drops the exit status and mixes stderr into the output,
    // so a refused command would read as a success.
    if (result.exitCode != 0) {
      final said = utf8
          .decode(result.stderr, allowMalformed: true)
          .trim()
          .replaceFirst(RegExp(r'^pulsar: '), '');
      throw PulsarCommandException(
        said.isNotEmpty
            ? said
            : result.exitCode == null
                ? 'The connection closed before the command finished.'
                : 'The command failed with exit status ${result.exitCode}.',
        exitCode: result.exitCode,
      );
    }
    return utf8.decode(result.stdout, allowMalformed: true);
  }

  @override
  Future<List<PulsarSession>> listSessions() async {
    final out = await _exec('/usr/bin/pulsar agent sessions --json');
    if (out.trim().isEmpty) return const [];
    final decoded = jsonDecode(out) as List<dynamic>;
    return decoded
        .whereType<Map<String, dynamic>>()
        .map(PulsarSession.fromJson)
        .toList();
  }

  @override
  Future<String> fetchDiff(String session, {required bool lastTurnOnly}) {
    final flag = lastTurnOnly ? ' --last-turn' : '';
    return _exec('/usr/bin/pulsar agent diff ${_shellQuote(session)}$flag');
  }

  @override
  Future<List<PulsarMessage>> listInbox() async {
    final out = await _exec('/usr/bin/pulsar agent inbox --everyone --json');
    if (out.trim().isEmpty) return const [];
    final decoded = jsonDecode(out) as List<dynamic>;
    return decoded
        .whereType<Map<String, dynamic>>()
        .map(PulsarMessage.fromJson)
        .toList();
  }

  @override
  Future<void> sendMessage({
    required String to,
    required String from,
    required String text,
    String? replyTo,
  }) async {
    var cmd =
        '/usr/bin/pulsar agent send ${_shellQuote(to)} --from ${_shellQuote(from)}';
    if (replyTo != null && replyTo.isNotEmpty) {
      cmd += ' --reply-to ${_shellQuote(replyTo)}';
    }
    cmd += ' ${_shellQuote(text)}';
    await _exec(cmd);
  }

  @override
  Future<void> markMessagesRead(List<String> ids, {required bool read}) async {
    if (ids.isEmpty) return;
    final flag = read ? '--set-read' : '--set-unread';
    final args = ids.map(_shellQuote).join(' ');
    await _exec('/usr/bin/pulsar agent inbox $flag $args');
  }

  @override
  Future<void> deleteMessages(List<String> ids) async {
    if (ids.isEmpty) return;
    final args = ids.map(_shellQuote).join(' ');
    await _exec('/usr/bin/pulsar agent inbox --delete $args');
  }

  @override
  Future<String> takeMessage({
    required String session,
    required String id,
  }) {
    return _exec(
      '/usr/bin/pulsar agent inbox ${_shellQuote(session)} --take ${_shellQuote(id)}',
    );
  }

  @override
  Future<void> startSession({
    required String agent,
    required String name,
    required String directory,
    required bool worktree,
    required bool sandbox,
  }) async {
    var cmd =
        '/usr/bin/pulsar agent run ${_shellQuote(agent)} --tmux ${_shellQuote(name)} --dir ${_shellPath(directory)}';
    if (worktree) cmd += ' --worktree';
    if (sandbox) cmd += ' --sandbox';
    await _exec(cmd);
  }

  @override
  Future<void> stopSession(String name) async {
    await _exec('/usr/bin/pulsar agent sessions --kill ${_shellQuote(name)}');
  }

  @override
  Future<void> archiveSession(String name) async {
    await _exec('/usr/bin/pulsar agent sessions --archive ${_shellQuote(name)}');
  }

  @override
  Future<void> unarchiveSession(String name) async {
    await _exec(
      '/usr/bin/pulsar agent sessions --unarchive ${_shellQuote(name)}',
    );
  }

  @override
  Future<void> renameSession(String name, String title) async {
    await _exec(
      '/usr/bin/pulsar agent sessions --title ${_shellQuote(name)} ${_shellQuote(title)}',
    );
  }

  @override
  Future<void> revertFile({
    required String session,
    required String path,
  }) async {
    // The app has asked already, and there is no terminal here for the CLI to
    // ask on: without --yes it changes nothing.
    await _exec(
      '/usr/bin/pulsar agent undo ${_shellQuote(session)} --file ${_shellQuote(path)} --yes',
    );
  }

  @override
  Future<void> setViewVisibility({
    required String viewTag,
    required bool shown,
  }) async {
    if (viewTag.isEmpty) return;
    final state = shown ? 'shown' : 'hidden';
    try {
      await _exec(
        '/usr/bin/pulsar agent sizes --view ${_shellQuote(viewTag)} $state',
      );
    } catch (_) {
      // Best-effort: older Pulsar hosts ignore unknown view flags safely.
    }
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
    final ssh = await _ensureConnected();
    final shell = await ssh.shell(
      pty: SSHPtyConfig(
        type: 'xterm-256color',
        width: cols.clamp(20, 400),
        height: rows.clamp(6, 200),
      ),
    );

    final outSub = shell.stdout.listen(onOutput);
    final errSub = shell.stderr.listen(onOutput);
    shell.done.whenComplete(() {
      outSub.cancel();
      errSub.cancel();
      onClose();
    });

    // Attach via Pulsar's app view mode (PULSAR_AGENT_VIEW=1): creates a
    // grouped tmux view with `status off`, `prefix None`, and
    // `destroy-unattached on`, matching desktop Pulsar Agents. When viewTag is
    // provided, the host marks hidden pooled views `ignore-size`.
    final tagEnv = (viewTag != null && viewTag.isNotEmpty)
        ? ' PULSAR_AGENT_VIEW_TAG=${_shellQuote(viewTag)}'
        : '';
    shell.write(
      Uint8List.fromList(
        utf8.encode(
          'exec env -u TMUX PULSAR_AGENT_VIEW=1 PULSAR_AGENT_VIEW_MOUSE=off$tagEnv TERM_PROGRAM=pulsar-agents /usr/bin/pulsar agent attach ${_shellQuote(session)}\n',
        ),
      ),
    );

    return TerminalStreamHandle(
      send: (data) => shell.write(data),
      resize: (newCols, newRows) => shell.resizeTerminal(
        newCols.clamp(20, 400),
        newRows.clamp(6, 200),
      ),
      close: () async {
        await outSub.cancel();
        await errSub.cancel();
        shell.close();
      },
    );
  }

  @override
  Future<TerminalStreamHandle> openShell({
    required String directory,
    required int cols,
    required int rows,
    required void Function(Uint8List data) onOutput,
    required void Function() onClose,
  }) async {
    final ssh = await _ensureConnected();
    final shell = await ssh.shell(
      pty: SSHPtyConfig(
        type: 'xterm-256color',
        width: cols.clamp(20, 400),
        height: rows.clamp(6, 200),
      ),
    );

    final outSub = shell.stdout.listen(onOutput);
    final errSub = shell.stderr.listen(onOutput);
    shell.done.whenComplete(() {
      outSub.cancel();
      errSub.cancel();
      onClose();
    });

    final targetDir = directory.trim().isEmpty ? '~' : directory.trim();
    shell.write(
      Uint8List.fromList(
        utf8.encode(
          'cd ${_shellPath(targetDir)} 2>/dev/null; clear; exec "\${SHELL:-/bin/bash}" -l\n',
        ),
      ),
    );

    return TerminalStreamHandle(
      send: (data) => shell.write(data),
      resize: (newCols, newRows) => shell.resizeTerminal(
        newCols.clamp(20, 400),
        newRows.clamp(6, 200),
      ),
      close: () async {
        await outSub.cancel();
        await errSub.cancel();
        shell.close();
      },
    );
  }

  @override
  void dispose() {
    _disposed = true;
    _livenessTimer?.cancel();
    _client?.close();
    _client = null;
  }
}

String _shellQuote(String s) => "'${s.replaceAll("'", "'\\''")}'";

String _shellPath(String path) {
  if (path == '~') return '"\$HOME"';
  if (path.startsWith('~/')) {
    return '"\$HOME"/${_shellQuote(path.substring(2))}';
  }
  return _shellQuote(path);
}

// MARK: - Demo Client (for instant preview & store review)

class _DemoDiffChunk {
  final String path;
  final bool inLastTurn;
  final String diff;
  final int additions;
  final int deletions;

  const _DemoDiffChunk({
    required this.path,
    required this.inLastTurn,
    required this.diff,
    required this.additions,
    required this.deletions,
  });
}

/// Interactive line editor for `DemoPulsarClient` terminals and shells.
/// Handles UTF-8 input, backspace, Ctrl+C/L/U/W, arrow-key history,
/// bracketed paste, and Tab completion.
class _DemoLineEditor {
  final String Function() promptBuilder;
  final void Function(String text) write;
  final void Function(String line) onSubmit;
  final List<String> Function(String currentLine)? onComplete;

  final List<String> _history = [];
  int _historyIdx = 0;
  String _buffer = '';
  bool _inPaste = false;
  final StringBuffer _pasteBuf = StringBuffer();

  _DemoLineEditor({
    required this.promptBuilder,
    required this.write,
    required this.onSubmit,
    this.onComplete,
  });

  void handleBytes(Uint8List data) {
    final text = utf8.decode(data, allowMalformed: true);
    var i = 0;
    while (i < text.length) {
      // Bracketed paste start / end markers
      if (text.startsWith('\x1B[200~', i)) {
        _inPaste = true;
        _pasteBuf.clear();
        i += 6;
        continue;
      }
      if (text.startsWith('\x1B[201~', i)) {
        _inPaste = false;
        final pasted = _pasteBuf.toString().replaceAll('\r\n', '\n');
        _pasteBuf.clear();
        final display = pasted.replaceAll('\n', '\r\n  ');
        _buffer += pasted;
        write(display);
        i += 6;
        continue;
      }
      if (_inPaste) {
        _pasteBuf.write(text[i]);
        i += 1;
        continue;
      }

      // CSI escape sequences (arrows, etc.)
      if (text[i] == '\x1B' && i + 2 < text.length && text[i + 1] == '[') {
        final code = text[i + 2];
        if (code == 'A') {
          _navigateHistory(-1);
          i += 3;
          continue;
        }
        if (code == 'B') {
          _navigateHistory(1);
          i += 3;
          continue;
        }
        // Skip other CSI sequences cleanly
        var end = i + 2;
        while (end < text.length &&
            text.codeUnitAt(end) >= 0x20 &&
            text.codeUnitAt(end) <= 0x3F) {
          end++;
        }
        i = (end < text.length) ? end + 1 : text.length;
        continue;
      }

      final ch = text[i];
      final cu = text.codeUnitAt(i);
      i += 1;

      if (ch == '\r' || ch == '\n') {
        // Consume paired \r\n as one submit
        if (ch == '\r' && i < text.length && text[i] == '\n') i += 1;
        write('\r\n');
        final submitted = _buffer;
        _buffer = '';
        if (submitted.trim().isNotEmpty &&
            (_history.isEmpty || _history.last != submitted.trim())) {
          _history.add(submitted.trim());
        }
        _historyIdx = _history.length;
        onSubmit(submitted);
        continue;
      }

      // Backspace / DEL
      if (cu == 0x7F || cu == 0x08) {
        if (_buffer.isNotEmpty) {
          final runes = _buffer.runes.toList();
          runes.removeLast();
          _buffer = String.fromCharCodes(runes);
          write('\b \b');
        }
        continue;
      }

      // Ctrl+C
      if (cu == 0x03) {
        _buffer = '';
        _historyIdx = _history.length;
        write('^C\r\n${promptBuilder()}');
        continue;
      }

      // Ctrl+L (clear screen)
      if (cu == 0x0C) {
        write('\x1B[2J\x1B[H${promptBuilder()}$_buffer');
        continue;
      }

      // Ctrl+U (clear current line)
      if (cu == 0x15) {
        _replaceBuffer('');
        continue;
      }

      // Ctrl+W (delete previous word)
      if (cu == 0x17) {
        final trimmed = _buffer.replaceFirst(RegExp(r'\S+\s*$'), '');
        _replaceBuffer(trimmed);
        continue;
      }

      // Tab completion
      if (cu == 0x09 && onComplete != null) {
        final matches = onComplete!(_buffer);
        if (matches.length == 1) {
          _replaceBuffer(matches.first);
        } else if (matches.length > 1) {
          write('\r\n\x1B[90m${matches.join('  ')}\x1B[0m\r\n${promptBuilder()}$_buffer');
        }
        continue;
      }

      // Ignore other control bytes
      if (cu < 0x20) continue;

      _buffer += ch;
      write(ch);
    }
  }

  void _navigateHistory(int delta) {
    if (_history.isEmpty) return;
    final next = (_historyIdx + delta).clamp(0, _history.length);
    if (next == _historyIdx) return;
    _historyIdx = next;
    _replaceBuffer(next < _history.length ? _history[next] : '');
  }

  void _replaceBuffer(String next) {
    final erase = '\b \b' * _buffer.runes.length;
    _buffer = next;
    write('$erase$next');
  }
}

class DemoPulsarClient implements PulsarTransport {
  late List<PulsarSession> _sessions;
  late List<PulsarMessage> _messages;
  final Set<String> _revertedFiles = {};
  final Map<String, List<_DemoDiffChunk>> _extraDiffs = {};
  final Map<String, bool> viewVisibilityLog = {};

  DemoPulsarClient() {
    final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;
    _sessions = [
      PulsarSession(
        name: 'rpi-port',
        agent: 'claude',
        state: SessionState.waiting,
        waitingFor: 'Notification',
        started: now - 2400,
        dir: '/var/home/demo/projects/pulsar',
        conversation: 'demo-1',
        snapshots: 4,
        usage: const SessionUsage(
          context: 84200,
          contextWindow: 200000,
          model: 'claude-opus-4',
          mode: 'acceptEdits',
        ),
        title: 'Raspberry Pi 4 arm64 image',
        lastActive: now - 45,
        project: '/var/home/demo/projects/pulsar',
        sandbox: 'off',
        staged: 1,
      ),
      PulsarSession(
        name: 'theme-contrast',
        agent: 'agy',
        state: SessionState.running,
        started: now - 900,
        dir: '/var/home/demo/projects/pulsar/.worktrees/theme-contrast',
        worktreeOf: '/var/home/demo/projects/pulsar',
        conversation: 'demo-2',
        snapshots: 2,
        usage: const SessionUsage(
          context: 158000,
          contextWindow: 200000,
          model: 'claude-sonnet-4',
          mode: 'default',
        ),
        title: 'WCAG contrast audit',
        lastActive: now - 5,
        project: '/var/home/demo/projects/pulsar',
        sandbox: 'on',
        staged: 0,
      ),
      PulsarSession(
        name: 'release-notes',
        agent: 'codex',
        state: SessionState.ended,
        started: now - 7200,
        dir: '/var/home/demo/projects/pulsar-site',
        conversation: 'demo-3',
        snapshots: 3,
        usage: const SessionUsage(
          context: 42000,
          contextWindow: 272000,
          model: 'gpt-5-codex',
        ),
        title: 'Release notes draft',
        lastActive: now - 1800,
        project: '/var/home/demo/projects/pulsar-site',
        exited: 0,
        sandbox: 'off',
        staged: 0,
      ),
      PulsarSession(
        name: 'shader-v2',
        agent: 'agy',
        state: SessionState.ended,
        started: now - 90000,
        dir: '/var/home/demo/projects/pulsar',
        conversation: 'demo-4',
        snapshots: 2,
        usage: const SessionUsage(
          context: 112000,
          contextWindow: 200000,
          model: 'claude-sonnet-4',
          mode: 'acceptEdits',
        ),
        title: 'Holiday shader v2 pass',
        lastActive: now - 86400,
        archived: now - 86400,
        project: '/var/home/demo/projects/pulsar',
        exited: 0,
        sandbox: 'off',
        staged: 0,
      ),
    ];

    _messages = [
      PulsarMessage(
        id: 'm${now - 180}-a1b2',
        at: now - 180,
        from: 'theme-contrast',
        to: 'rpi-port',
        text:
            'Glass defaults are off on rpi in theme.rs, and WCAG AA passed on all 24 themes.',
        read: false,
      ),
      PulsarMessage(
        id: 'm${now - 920}-c3d4',
        at: now - 920,
        from: 'release-notes',
        to: 'rpi-port',
        text: 'Phone pairing docs are updated and ready for review.',
        read: true,
      ),
    ];
  }

  @override
  Future<List<PulsarSession>> listSessions() async => List.of(_sessions);

  List<_DemoDiffChunk> _chunksForSession(String session) {
    final base = switch (session) {
      'rpi-port' => const [
          _DemoDiffChunk(
            path:
                'system_files.rpi/usr/share/glib-2.0/schemas/zz1-pulsar-theme.gschema.override',
            inLastTurn: false,
            additions: 6,
            deletions: 1,
            diff: '''diff --git a/system_files.rpi/usr/share/glib-2.0/schemas/zz1-pulsar-theme.gschema.override b/system_files.rpi/usr/share/glib-2.0/schemas/zz1-pulsar-theme.gschema.override
--- a/system_files.rpi/usr/share/glib-2.0/schemas/zz1-pulsar-theme.gschema.override
+++ b/system_files.rpi/usr/share/glib-2.0/schemas/zz1-pulsar-theme.gschema.override
@@ -1,6 +1,11 @@
 [org.gnome.shell]
-enabled-extensions=['gamescale@arclight.digital', 'pulsar-theme@arclight.digital']
+enabled-extensions=['pulsar-theme@arclight.digital']
+
+[org.gnome.shell.extensions.pulsar-theme]
+glass=false
+window-glass=false
+lighting=false
''',
          ),
          _DemoDiffChunk(
            path: 'rust/pulsar-cli/src/pair.rs',
            inLastTurn: true,
            additions: 3,
            deletions: 0,
            diff: '''diff --git a/rust/pulsar-cli/src/pair.rs b/rust/pulsar-cli/src/pair.rs
--- a/rust/pulsar-cli/src/pair.rs
+++ b/rust/pulsar-cli/src/pair.rs
@@ -42,6 +42,9 @@ pub fn pair_code_uri(code: &PairPayload) -> String {
     let mut q = vec![
         ("i", code.id.clone()),
         ("u", code.user.clone()),
+        ("p", code.port.to_string()),
+        ("h", code.addresses.join(",")),
+        ("n", code.machine.clone()),
     ];
     format!("pulsar-pair://v1?{}", encode_query(&q))
 }
''',
          ),
        ],
      'theme-contrast' => const [
          _DemoDiffChunk(
            path: 'rust/pulsar-theme/src/palette.rs',
            inLastTurn: true,
            additions: 5,
            deletions: 1,
            diff: '''diff --git a/rust/pulsar-theme/src/palette.rs b/rust/pulsar-theme/src/palette.rs
--- a/rust/pulsar-theme/src/palette.rs
+++ b/rust/pulsar-theme/src/palette.rs
@@ -118,7 +118,11 @@ pub fn check_contrast(fg: Rgb, bg: Rgb) -> f64 {
     let hi = l1.max(l2);
     let lo = l1.min(l2);
-    (hi + 0.05) / (lo + 0.05)
+    let ratio = (hi + 0.05) / (lo + 0.05);
+    debug_assert!(
+        ratio >= 4.5,
+        "text pair falls below WCAG AA ({ratio:.2}:1)"
+    );
+    ratio
 }
''',
          ),
          _DemoDiffChunk(
            path: 'system_files/usr/share/pulsar/themes/pulsar/theme.toml',
            inLastTurn: false,
            additions: 2,
            deletions: 2,
            diff: '''diff --git a/system_files/usr/share/pulsar/themes/pulsar/theme.toml b/system_files/usr/share/pulsar/themes/pulsar/theme.toml
--- a/system_files/usr/share/pulsar/themes/pulsar/theme.toml
+++ b/system_files/usr/share/pulsar/themes/pulsar/theme.toml
@@ -14,8 +14,8 @@ accent = "#3ECBFF"
 [light]
 surface = "#F4F6FC"
 card = "#FFFFFF"
-dim = "#5D6582"
-muted = "#737B96"
+dim = "#3D4560"
+muted = "#515A76"
''',
          ),
        ],
      'release-notes' => const [
          _DemoDiffChunk(
            path: 'src/pages/agents.astro',
            inLastTurn: true,
            additions: 4,
            deletions: 1,
            diff: '''diff --git a/src/pages/agents.astro b/src/pages/agents.astro
--- a/src/pages/agents.astro
+++ b/src/pages/agents.astro
@@ -28,7 +28,10 @@
   <section class="mobile-sync">
     <h2>Take your sessions with you</h2>
-    <p>Follow running agents from iPhone or Android over SSH.</p>
+    <p>
+      Follow running agents from iPhone, iPad, or Android over SSH with a
+      3-pane tablet workspace, docked Changes rail, and integrated shell.
+    </p>
   </section>
''',
          ),
          _DemoDiffChunk(
            path: 'CHANGELOG.md',
            inLastTurn: false,
            additions: 5,
            deletions: 0,
            diff: '''diff --git a/CHANGELOG.md b/CHANGELOG.md
--- a/CHANGELOG.md
+++ b/CHANGELOG.md
@@ -1,5 +1,10 @@
 # Changelog
 
+## 0.2.0
+- Tablet 3-pane workspace with docked Changes/Inbox rail and bottom shell split.
+- Per-file Revert from the Changes rail (`pulsar agent undo --file`).
+- Unified All machines view across paired Pulsar hosts.
+
 ## 0.1.0
 - Initial mobile release with QR pairing, live terminal, and Inbox.
''',
          ),
        ],
      'shader-v2' => const [
          _DemoDiffChunk(
            path: 'assets/shaders/holiday/bough.glsl',
            inLastTurn: true,
            additions: 4,
            deletions: 1,
            diff: '''diff --git a/assets/shaders/holiday/bough.glsl b/assets/shaders/holiday/bough.glsl
--- a/assets/shaders/holiday/bough.glsl
+++ b/assets/shaders/holiday/bough.glsl
@@ -184,7 +184,10 @@ vec3 renderBough(vec2 uv, float dawn) {
     vec3 col = pineLayer(uv, 0, dawn);
-    col = mix(col, baubleColor(uv), baubleMask(uv));
+    // Interleave ornaments between deep and front bough layers
+    float depthOcc = boughAlpha(uv, 1);
+    col = mix(col, baubleColor(uv), baubleMask(uv) * (1.0 - 0.72 * depthOcc));
+    col = mix(col, pineLayer(uv, 1, dawn), depthOcc);
     return col;
 }
''',
          ),
        ],
      _ => const <_DemoDiffChunk>[],
    };

    final extras = _extraDiffs[session] ?? const <_DemoDiffChunk>[];
    return [
      for (final c in [...base, ...extras])
        if (!_revertedFiles.contains('$session::${c.path}')) c,
    ];
  }

  @override
  Future<String> fetchDiff(String session, {required bool lastTurnOnly}) async {
    final chunks = _chunksForSession(session)
        .where((c) => !lastTurnOnly || c.inLastTurn);
    final buf = StringBuffer();
    for (final c in chunks) {
      buf.write(c.diff);
    }
    return buf.toString();
  }

  @override
  Future<List<PulsarMessage>> listInbox() async => List.of(_messages);

  @override
  Future<void> sendMessage({
    required String to,
    required String from,
    required String text,
    String? replyTo,
  }) async {
    final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;
    _messages.add(PulsarMessage(
      id: 'm$now-demo',
      at: now,
      from: from,
      to: to,
      text: text,
      re: replyTo,
      read: false,
    ));
    _recountStaged();
  }

  @override
  Future<void> markMessagesRead(List<String> ids, {required bool read}) async {
    final set = ids.toSet();
    _messages = _messages
        .map((m) => set.contains(m.id) ? m.copyWith(read: read) : m)
        .toList();
    _recountStaged();
  }

  @override
  Future<void> deleteMessages(List<String> ids) async {
    final set = ids.toSet();
    final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;
    _messages = _messages
        .map((m) => set.contains(m.id) ? m.copyWith(deleted: now) : m)
        .toList();
    _recountStaged();
  }

  @override
  Future<String> takeMessage({
    required String session,
    required String id,
  }) async {
    final match = _messages.where((m) => m.id == id).firstOrNull;
    await markMessagesRead([id], read: true);
    if (match == null) return '';
    return '[From ${match.senderLabel}, via Pulsar, id ${match.id}]\n${match.text}';
  }

  @override
  Future<void> startSession({
    required String agent,
    required String name,
    required String directory,
    required bool worktree,
    required bool sandbox,
  }) async {
    final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;
    _sessions.insert(
      0,
      PulsarSession(
        name: name,
        agent: agent,
        state: SessionState.running,
        started: now,
        dir: directory,
        worktreeOf: worktree ? directory : null,
        lastActive: now,
        project: directory,
        sandbox: sandbox ? 'on' : 'off',
      ),
    );
  }

  @override
  Future<void> stopSession(String name) async {
    _sessions = _sessions
        .map((s) => s.name == name
            ? s.copyWith(
                state: SessionState.ended,
                clearWaitingFor: true,
                exited: 0,
              )
            : s)
        .toList();
  }

  @override
  Future<void> archiveSession(String name) async {
    final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;
    _sessions = _sessions
        .map((s) => s.name == name
            ? s.copyWith(
                state: SessionState.ended,
                clearWaitingFor: true,
                archived: now,
                exited: 0,
              )
            : s)
        .toList();
  }

  @override
  Future<void> unarchiveSession(String name) async {
    _sessions = _sessions
        .map((s) => s.name == name ? s.copyWith(clearArchived: true) : s)
        .toList();
  }

  @override
  Future<void> renameSession(String name, String title) async {
    _sessions = _sessions
        .map((s) => s.name == name
            ? (title.isEmpty
                ? s.copyWith(clearTitle: true)
                : s.copyWith(title: title))
            : s)
        .toList();
  }

  @override
  Future<void> revertFile({
    required String session,
    required String path,
  }) async {
    _revertedFiles.add('$session::$path');
  }

  @override
  Future<void> setViewVisibility({
    required String viewTag,
    required bool shown,
  }) async {
    viewVisibilityLog[viewTag] = shown;
  }

  String _initialAgentTranscript(String sessionName, int cols, int rows) {
    final s = _sessions.where((x) => x.name == sessionName).firstOrNull;
    final dir = (s?.dir ?? '~/projects/pulsar')
        .replaceFirst('/var/home/demo', '~');
    final agent = s?.agent ?? 'claude';
    final model = s?.usage?.shortModelName ?? agent;

    switch (sessionName) {
      case 'rpi-port':
        return '\x1B[90m╭─\x1B[0m \x1B[1;36m$agent\x1B[0m \x1B[90m·\x1B[0m \x1B[1m$model\x1B[0m \x1B[90m· $dir (${cols}x$rows · demo)\x1B[0m\r\n'
            '\x1B[32m●\x1B[0m \x1B[1mRead\x1B[0m(\x1B[36msystem_files.rpi/usr/share/glib-2.0/schemas/zz1-pulsar-theme.gschema.override\x1B[0m)\r\n'
            '  \x1B[90m└ Disabled glass, window-glass, and lighting defaults for Pi 4.\x1B[0m\r\n'
            '\x1B[32m●\x1B[0m \x1B[1mEdit\x1B[0m(\x1B[36mrust/pulsar-cli/src/pair.rs\x1B[0m) \x1B[32m+3\x1B[0m \x1B[31m-0\x1B[0m\r\n'
            '\x1B[32m●\x1B[0m \x1B[1mBash\x1B[0m(cargo test -p pulsar-cli pair)\r\n'
            '  \x1B[90m└ test result:\x1B[0m \x1B[32mok\x1B[0m\x1B[90m. 14 passed; 0 failed; finished in 0.42s\x1B[0m\r\n\r\n'
            '\x1B[1;36m● Waiting for your reply\x1B[0m\r\n'
            '  Ready to build the arm64 rootfs image with glass defaults off.\r\n'
            '  \x1B[90mType "yes" to proceed, paste a diff comment or Inbox note, or try "/help".\x1B[0m\r\n\r\n';
      case 'theme-contrast':
        return '\x1B[90m╭─\x1B[0m \x1B[1;34mAntigravity CLI\x1B[0m \x1B[90m·\x1B[0m \x1B[1m$model\x1B[0m \x1B[90m· $dir · sandboxed\x1B[0m\r\n'
            '\x1B[90m▾ Thought for 4s, 218 tokens\x1B[0m\r\n'
            '  Verified dim and muted foreground ratios across all 24 themes in light and dark.\r\n'
            '\x1B[32m●\x1B[0m \x1B[1mEdit\x1B[0m(\x1B[36mrust/pulsar-theme/src/palette.rs\x1B[0m) \x1B[32m+5\x1B[0m \x1B[31m-1\x1B[0m\r\n'
            '\x1B[32m●\x1B[0m \x1B[1mEdit\x1B[0m(\x1B[36msystem_files/usr/share/pulsar/themes/pulsar/theme.toml\x1B[0m) \x1B[32m+2\x1B[0m \x1B[31m-2\x1B[0m\r\n'
            '\x1B[32m●\x1B[0m \x1B[1mBash\x1B[0m(cargo test -p pulsar-theme contrast)\r\n'
            '  \x1B[90m└\x1B[0m \x1B[32m24/24 themes passed WCAG AA (>= 4.5:1)\x1B[0m\r\n'
            '\x1B[36m●\x1B[0m Auditing disabled control borders next. \x1B[90mType a prompt or "/help".\x1B[0m\r\n\r\n';
      case 'release-notes':
        return '\x1B[90m╭─\x1B[0m \x1B[1;35mcodex\x1B[0m \x1B[90m·\x1B[0m \x1B[1m$model\x1B[0m \x1B[90m· $dir\x1B[0m\r\n'
            '\x1B[32m●\x1B[0m Updated \x1B[36msrc/pages/agents.astro\x1B[0m and \x1B[36mCHANGELOG.md\x1B[0m for 0.2.0.\r\n'
            '\x1B[90mSession resumed in demo mode. Type a prompt or "/help".\x1B[0m\r\n\r\n';
      default:
        return '\x1B[90m╭─\x1B[0m \x1B[1;36m$agent\x1B[0m \x1B[90m·\x1B[0m \x1B[1m$sessionName\x1B[0m \x1B[90m· $dir (demo)\x1B[0m\r\n'
            '\x1B[90mReady for your prompt. Try "test", "diff", "status", or "/help".\x1B[0m\r\n\r\n';
    }
  }

  String _respondToAgentInput(String sessionName, String rawLine) {
    final trimmed = rawLine.trim();
    if (trimmed.isEmpty) return '';

    final lower = trimmed.toLowerCase();
    final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;
    final s = _sessions.where((x) => x.name == sessionName).firstOrNull;

    // Bump lastActive and context slightly on interaction
    _sessions = _sessions.map((item) {
      if (item.name != sessionName) return item;
      final nextCtx = (item.usage?.context ?? 12000) + 1200;
      return item.copyWith(
        lastActive: now,
        usage: SessionUsage(
          context: nextCtx,
          contextWindow: item.usage?.contextWindow,
          model: item.usage?.model ?? item.agent,
          mode: item.usage?.mode,
        ),
      );
    }).toList();

    if (lower == '/help' || lower == 'help') {
      return '\x1B[1mDemo agent commands:\x1B[0m\r\n'
          '  \x1B[36myes\x1B[0m / \x1B[36mproceed\x1B[0m   Confirm pending step and mark session running\r\n'
          '  \x1B[36mtest\x1B[0m / \x1B[36mcheck\x1B[0m    Run simulated test suite\r\n'
          '  \x1B[36mdiff\x1B[0m            List active changes in this session\r\n'
          '  \x1B[36mstatus\x1B[0m          Show model, context, and sandbox details\r\n'
          '  \x1B[90mTip: tap any line in Changes or paste from Inbox to send structured notes.\x1B[0m\r\n';
    }

    // Structured diff review comment: `path/to/file:42: comment`
    final reviewMatch = RegExp(r'^([^:\s]+):(\d+):\s*(.+)$').firstMatch(trimmed);
    if (reviewMatch != null) {
      final file = reviewMatch.group(1)!;
      final lineNum = reviewMatch.group(2)!;
      final note = reviewMatch.group(3)!;
      return '\x1B[32m●\x1B[0m \x1B[1mRead\x1B[0m(\x1B[36m$file:$lineNum\x1B[0m)\r\n'
          '\x1B[32m●\x1B[0m \x1B[1mEdit\x1B[0m(\x1B[36m$file\x1B[0m) \x1B[90m(applied review note: "$note")\x1B[0m\r\n'
          '\x1B[90m  Snapshot saved. Open Changes to inspect or Revert.\x1B[0m\r\n';
    }

    // Pasted Pulsar Inbox message
    final inboxMatch = RegExp(r'^\[From ([^,\]]+), via Pulsar').firstMatch(trimmed);
    if (inboxMatch != null) {
      final sender = inboxMatch.group(1)!;
      return '\x1B[36m●\x1B[0m Received message from \x1B[1m$sender\x1B[0m.\r\n'
          '  Cross-checked against current branch changes; no conflicts found.\r\n';
    }

    if (lower == 'test' || lower == '/test' || lower == 'check') {
      return '\x1B[32m●\x1B[0m \x1B[1mBash\x1B[0m(./scripts/check.sh --fast)\r\n'
          '  \x1B[90mrunning 24 tests...\x1B[0m\r\n'
          '  \x1B[32mtest result: ok. 24 passed; 0 failed; 0 ignored; finished in 1.18s\x1B[0m\r\n';
    }

    if (lower == 'diff' || lower == '/diff') {
      final chunks = _chunksForSession(sessionName);
      if (chunks.isEmpty) {
        return '\x1B[90mNo uncommitted changes in $sessionName.\x1B[0m\r\n';
      }
      final lines = chunks
          .map((c) =>
              '  \x1B[36m${c.path}\x1B[0m  \x1B[32m+${c.additions}\x1B[0m \x1B[31m-${c.deletions}\x1B[0m')
          .join('\r\n');
      return '$lines\r\n';
    }

    if (lower == 'status' || lower == '/status') {
      final model = s?.usage?.shortModelName ?? s?.agent ?? 'agent';
      final ctx = s?.usage?.formattedContext ?? '12k';
      final sandbox = s?.isSandboxed == true ? 'on' : 'off';
      return '  Session: \x1B[1m$sessionName\x1B[0m  Model: \x1B[36m$model\x1B[0m  Context: $ctx  Sandbox: $sandbox\r\n';
    }

    if (lower == 'yes' ||
        lower == 'y' ||
        lower == 'proceed' ||
        lower == 'run' ||
        lower == 'go' ||
        lower == 'commit') {
      _sessions = _sessions
          .map((item) => item.name == sessionName &&
                  item.state == SessionState.waiting
              ? item.copyWith(state: SessionState.running, clearWaitingFor: true)
              : item)
          .toList();
      return '\x1B[32m●\x1B[0m \x1B[1mBash\x1B[0m(pulsar-build rootfs --arch arm64 --profile rpi)\r\n'
          '  \x1B[90m└ Verified gschema override & pair URI tests.\x1B[0m\r\n'
          '  \x1B[32mDone.\x1B[0m Ready for your next instruction.\r\n';
    }

    // For brand-new sessions without existing diff, synthesize a small sample diff
    if (_chunksForSession(sessionName).isEmpty) {
      final safeName = sessionName.replaceAll(RegExp(r'[^a-zA-Z0-9_-]'), '_');
      _extraDiffs.putIfAbsent(sessionName, () => []).add(
            _DemoDiffChunk(
              path: 'src/$safeName.rs',
              inLastTurn: true,
              additions: 4,
              deletions: 0,
              diff: '''diff --git a/src/$safeName.rs b/src/$safeName.rs
--- /dev/null
+++ b/src/$safeName.rs
@@ -0,0 +1,4 @@
+// Drafted in demo session: $trimmed
+pub fn run() -> bool {
+    true
+}
''',
            ),
          );
      _sessions = _sessions
          .map((item) => item.name == sessionName
              ? item.copyWith(snapshots: item.snapshots + 1)
              : item)
          .toList();
      return '\x1B[32m●\x1B[0m \x1B[1mWrite\x1B[0m(\x1B[36msrc/$safeName.rs\x1B[0m) \x1B[32m+4\x1B[0m\r\n'
          '  Drafted a stub for "$trimmed". Open the Changes rail to review or revert it.\r\n';
    }

    return '\x1B[36m●\x1B[0m Noted: "$trimmed"\r\n'
        '  \x1B[90m(Demo mode: pair a Pulsar machine to run live coding agents over SSH.)\x1B[0m\r\n';
  }

  String _respondToShellCommand(String directory, String rawLine) {
    final trimmed = rawLine.trim();
    if (trimmed.isEmpty) return '';
    final parts = trimmed.split(RegExp(r'\s+'));
    final cmd = parts.first;
    final args = parts.skip(1).toList();
    final isSite = directory.contains('pulsar-site');

    // Find a session matching this directory to reflect live diff state
    final matchingSession = _sessions
        .where((s) => s.dir == directory || s.project == directory)
        .firstOrNull;
    final activeChunks = matchingSession != null
        ? _chunksForSession(matchingSession.name)
        : const <_DemoDiffChunk>[];

    switch (cmd) {
      case 'help':
        return '\x1B[1mDemo shell commands:\x1B[0m\r\n'
            '  pwd, ls, git status, git diff, git log, cargo test,\r\n'
            '  pulsar status, pulsar doctor, pulsar agent sessions,\r\n'
            '  pulsar theme list, whoami, uname, echo, clear\r\n';
      case 'pwd':
        return '$directory\r\n';
      case 'whoami':
        return 'demo\r\n';
      case 'uname':
        return args.contains('-a')
            ? 'Linux pulsar-demo 6.13.4-200.fc45.x86_64 #1 SMP PREEMPT_DYNAMIC x86_64 GNU/Linux\r\n'
            : 'Linux\r\n';
      case 'clear':
        return '\x1B[2J\x1B[H';
      case 'echo':
        return '${args.join(' ')}\r\n';
      case 'ls':
      case 'll':
        if (isSite) {
          return '\x1B[34massets-static/\x1B[0m  \x1B[34mpublic/\x1B[0m  \x1B[34msrc/\x1B[0m  CHANGELOG.md  astro.config.mjs  package.json\r\n';
        }
        return '\x1B[34massets/\x1B[0m  \x1B[34mbuild/\x1B[0m  \x1B[34mdocs/\x1B[0m  \x1B[34mmobile/\x1B[0m  \x1B[34mrust/\x1B[0m  \x1B[34mscripts/\x1B[0m  \x1B[34msystem_files/\x1B[0m  Containerfile\r\n';
      case 'git':
        final sub = args.firstOrNull ?? '';
        if (sub == 'status') {
          final branch = matchingSession?.isWorktree == true
              ? matchingSession!.name
              : 'main';
          if (activeChunks.isEmpty) {
            return 'On branch \x1B[36m$branch\x1B[0m\r\nnothing to commit, working tree clean\r\n';
          }
          final files = activeChunks
              .map((c) => '\t\x1B[31mmodified:   ${c.path}\x1B[0m')
              .join('\r\n');
          return 'On branch \x1B[36m$branch\x1B[0m\r\nChanges not staged for commit:\r\n$files\r\n';
        }
        if (sub == 'diff') {
          if (activeChunks.isEmpty) return '';
          if (args.contains('--stat')) {
            return '${activeChunks.map((c) => ' ${c.path} | ${c.additions + c.deletions} \x1B[32m+\x1B[0m\x1B[31m-\x1B[0m').join('\r\n')}\r\n';
          }
          final out = StringBuffer();
          for (final c in activeChunks) {
            for (final line in c.diff.split('\n')) {
              if (line.startsWith('+') && !line.startsWith('+++')) {
                out.write('\x1B[32m$line\x1B[0m\r\n');
              } else if (line.startsWith('-') && !line.startsWith('---')) {
                out.write('\x1B[31m$line\x1B[0m\r\n');
              } else if (line.startsWith('@@')) {
                out.write('\x1B[36m$line\x1B[0m\r\n');
              } else if (line.isNotEmpty) {
                out.write('$line\r\n');
              }
            }
          }
          return out.toString();
        }
        if (sub == 'log') {
          return '\x1B[33md76f03d5\x1B[0m mobile: add desktop-parity 3-pane tablet layout and shell split\r\n'
              '\x1B[33m27363b86\x1B[0m agents: keep Changes rail closed when widening from a narrow window\r\n'
              '\x1B[33m8c2f4beb\x1B[0m theme: holiday shader v2 bough depth and ornament placement\r\n';
        }
        return 'usage: git <status|diff|log>\r\n';
      case 'cargo':
        if (args.firstOrNull == 'test') {
          return '   Compiling pulsar-cli v0.4.0\r\n'
              '    Finished `test` profile [unoptimized + debuginfo] in 0.84s\r\n'
              '     Running unittests src/main.rs\r\n'
              'test result: \x1B[32mok\x1B[0m. 14 passed; 0 failed; 0 ignored\r\n';
        }
        return 'demo cargo: try "cargo test"\r\n';
      case 'pulsar':
        final sub = args.firstOrNull ?? '';
        if (sub == 'doctor') {
          return '\x1B[32m✓\x1B[0m image signature verified (Rekor)\r\n'
              '\x1B[32m✓\x1B[0m greenboot health checks healthy\r\n'
              '\x1B[32m✓\x1B[0m flatpak-gl extension matches host driver\r\n'
              '\x1B[32m✓\x1B[0m agent tmux server reachable\r\n';
        }
        if (sub == 'status') {
          return 'Booted: ghcr.io/arclight-digital/pulsar:nvidia-open (demo)\r\n'
              'Pinned: yes   Staged update: none\r\n';
        }
        if (sub == 'theme') {
          return 'pulsar (active)  pulsar-holo  catppuccin  tokyo-night  nord  rose-pine  gruvbox  dracula\r\n';
        }
        if (sub == 'agent') {
          final rows = _sessions
              .where((s) => !s.isArchived)
              .map((s) =>
                  '  ${s.name.padRight(16)} ${(s.agent ?? '-').padRight(8)} ${s.statusPhrase}')
              .join('\r\n');
          return '$rows\r\n';
        }
        return 'demo pulsar: try "pulsar doctor", "pulsar status", "pulsar agent sessions", or "pulsar theme list"\r\n';
      default:
        return 'bash: $cmd: command not found \x1B[90m(demo shell: type "help")\x1B[0m\r\n';
    }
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
    _sessions = _sessions
        .map((s) => s.name == session && s.state == SessionState.ended
            ? s.copyWith(state: SessionState.running, clearExited: true)
            : s)
        .toList();

    void emit(String s) => onOutput(Uint8List.fromList(utf8.encode(s)));
    const prompt = '\x1B[1;36m>\x1B[0m ';

    final editor = _DemoLineEditor(
      promptBuilder: () => prompt,
      write: emit,
      onComplete: (buf) {
        const cmds = ['/help', '/status', '/diff', '/test', 'yes', 'test'];
        return cmds.where((c) => c.startsWith(buf)).toList();
      },
      onSubmit: (line) {
        final reply = _respondToAgentInput(session, line);
        if (reply.isNotEmpty) emit(reply);
        emit(prompt);
      },
    );

    final banner = '${_initialAgentTranscript(session, cols, rows)}$prompt';
    scheduleMicrotask(() => emit(banner));

    return TerminalStreamHandle(
      send: editor.handleBytes,
      resize: (_, __) {},
      close: () async => onClose(),
    );
  }

  @override
  Future<TerminalStreamHandle> openShell({
    required String directory,
    required int cols,
    required int rows,
    required void Function(Uint8List data) onOutput,
    required void Function() onClose,
  }) async {
    final folder =
        directory.split('/').where((p) => p.isNotEmpty).lastOrNull ?? '~';
    final prompt = '\x1B[1;34mdemo@pulsar\x1B[0m:\x1B[36m$folder\x1B[0m\$ ';
    void emit(String s) => onOutput(Uint8List.fromList(utf8.encode(s)));

    final editor = _DemoLineEditor(
      promptBuilder: () => prompt,
      write: emit,
      onComplete: (buf) {
        const cmds = [
          'ls',
          'pwd',
          'git status',
          'git diff',
          'git log',
          'cargo test',
          'pulsar doctor',
          'pulsar status',
          'pulsar agent sessions',
          'pulsar theme list',
          'clear',
          'help',
        ];
        return cmds.where((c) => c.startsWith(buf)).toList();
      },
      onSubmit: (line) {
        final reply = _respondToShellCommand(directory, line);
        if (reply.isNotEmpty) emit(reply);
        emit(prompt);
      },
    );

    scheduleMicrotask(() => emit(prompt));

    return TerminalStreamHandle(
      send: editor.handleBytes,
      resize: (_, __) {},
      close: () async => onClose(),
    );
  }

  void _recountStaged() {
    _sessions = _sessions.map((s) {
      final count =
          _messages.where((m) => m.to == s.name && m.isWaiting).length;
      return s.copyWith(staged: count);
    }).toList();
  }

  @override
  void dispose() {}
}
