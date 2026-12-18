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
    required void Function(Uint8List data) send,
    required void Function(int cols, int rows) resize,
    required Future<void> Function() close,
  })  : _send = send,
        _resize = resize,
        _close = close;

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

// MARK: - Real SSH Client (`dartssh2`)

class SSHPulsarClient implements PulsarTransport {
  final HostConfig host;
  SSHClient? _client;
  Future<SSHClient>? _connecting;

  SSHPulsarClient(this.host);

  Future<SSHClient> _ensureConnected() async {
    final existing = _client;
    if (existing != null && !existing.isClosed) {
      return existing;
    }
    if (_connecting != null) {
      return _connecting!;
    }
    final future = _connectFresh();
    _connecting = future;
    try {
      final connected = await future;
      _client = connected;
      return connected;
    } finally {
      _connecting = null;
    }
  }

  Future<SSHClient> _connectFresh() async {
    final identities = await KeychainStore.sshIdentities(host.keyId);
    final addresses = host.allAddresses;
    Object? lastError;

    for (final address in addresses) {
      var hostKeyMismatch = false;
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
          onVerifyHostKey: (type, fingerprint) {
            final pinned = host.hostKey;
            if (pinned == null || pinned.isEmpty) {
              // Manually added host without pinned key
              return true;
            }
            final ok = OpenSSHKeyCodec.verifyHostKey(
              pinnedOpenSSHLine: pinned,
              serverType: type,
              serverFingerprint: fingerprint,
            );
            if (!ok) hostKeyMismatch = true;
            return ok;
          },
        );
        await candidate.authenticated.timeout(const Duration(seconds: 12));
        return candidate;
      } catch (e) {
        candidate?.close();
        if (hostKeyMismatch) {
          throw PairingException(PairingErrorKind.wrongHostKey, address);
        }
        lastError = e;
      }
    }

    if (lastError != null) throw lastError;
    throw PairingException(PairingErrorKind.unreachable, host.hostname);
  }

  Future<String> _exec(String command) async {
    final ssh = await _ensureConnected();
    final bytes = await ssh.run(command);
    return utf8.decode(bytes, allowMalformed: true);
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
    await _exec(
      '/usr/bin/pulsar agent undo ${_shellQuote(session)} --file ${_shellQuote(path)}',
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
        width: cols.clamp(40, 400),
        height: rows.clamp(12, 200),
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
        width: cols.clamp(40, 400),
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

class DemoPulsarClient implements PulsarTransport {
  late List<PulsarSession> _sessions;
  late List<PulsarMessage> _messages;
  final Set<String> _revertedFiles = {};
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
        usage: const SessionUsage(context: 42000, model: 'gpt-5-codex'),
        title: 'Release notes draft',
        lastActive: now - 1800,
        project: '/var/home/demo/projects/pulsar-site',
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

  @override
  Future<String> fetchDiff(String session, {required bool lastTurnOnly}) async {
    final chunks = <(String, String)>[
      (
        'system_files.rpi/usr/share/glib-2.0/schemas/zz1-pulsar-theme.gschema.override',
        '''diff --git a/system_files.rpi/usr/share/glib-2.0/schemas/zz1-pulsar-theme.gschema.override b/system_files.rpi/usr/share/glib-2.0/schemas/zz1-pulsar-theme.gschema.override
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
      (
        'rust/pulsar-cli/src/pair.rs',
        '''diff --git a/rust/pulsar-cli/src/pair.rs b/rust/pulsar-cli/src/pair.rs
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
    ];
    final buf = StringBuffer();
    for (final (path, chunk) in chunks) {
      if (!_revertedFiles.contains('$session::$path')) {
        buf.write(chunk);
      }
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

    final banner =
        '\x1B[1;36m● Demo terminal:\x1B[0m \x1B[1m$session\x1B[0m (${cols}x$rows)\r\n'
        '\x1B[90mType below, tap the prompt button at bottom left for multi-line input, or pair a Pulsar machine.\x1B[0m\r\n\r\n> ';
    scheduleMicrotask(() => onOutput(Uint8List.fromList(utf8.encode(banner))));

    return TerminalStreamHandle(
      send: (data) {
        final str = utf8.decode(data, allowMalformed: true);
        if (str.contains('\r') || str.contains('\n')) {
          final cleaned = str
              .replaceAll('\x1B[200~', '')
              .replaceAll('\x1B[201~', '')
              .replaceAll('\r', '')
              .replaceAll('\n', '');
          final echo = cleaned.isEmpty ? '' : '$cleaned\r\n';
          onOutput(Uint8List.fromList(
            utf8.encode('$echo\x1B[32m[demo]\x1B[0m sent to $session.\r\n> '),
          ));
        } else {
          onOutput(data);
        }
      },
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
    final folder = directory.split('/').where((p) => p.isNotEmpty).lastOrNull ?? '~';
    final banner =
        '\x1B[1;34mdemo@pulsar\x1B[0m:\x1B[36m$folder\x1B[0m\$ ';
    scheduleMicrotask(() => onOutput(Uint8List.fromList(utf8.encode(banner))));

    return TerminalStreamHandle(
      send: (data) {
        final str = utf8.decode(data, allowMalformed: true);
        if (str.contains('\r') || str.contains('\n')) {
          final cmd = str.replaceAll('\r', '').replaceAll('\n', '');
          final out = cmd.isEmpty ? '\r\n' : '$cmd\r\n';
          onOutput(Uint8List.fromList(
            utf8.encode('$out\x1B[1;34mdemo@pulsar\x1B[0m:\x1B[36m$folder\x1B[0m\$ '),
          ));
        } else {
          onOutput(data);
        }
      },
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
