import 'dart:async';
import 'dart:math' as math;
import '../models/pulsar_models.dart';
import '../ssh/pulsar_client.dart';
import '../views/terminal_view.dart';

/// Pooled live terminal entry (either an attached agent session or a per-session
/// integrated shell). Keeps the xterm buffer and SSH stream alive across tablet
/// session switches so navigating the sidebar feels instantaneous like desktop
/// Pulsar Agents' `GtkStack`.
class PooledTerminal {
  final String key;
  final String hostId;
  final String? sessionName;
  final String? shellDirectory;
  final String viewTag;
  final PulsarTransport transport;
  final TerminalControllerBridge bridge;
  bool shown = false;

  PooledTerminal({
    required this.key,
    required this.hostId,
    required this.viewTag,
    required this.transport,
    required this.bridge,
    this.sessionName,
    this.shellDirectory,
  });

  bool get isShell => shellDirectory != null;
}

/// Bounded LRU pool of live `TerminalControllerBridge` instances.
///
/// Agent terminals are tagged with `PULSAR_AGENT_VIEW_TAG` and marked `hidden`
/// via `pulsar agent sizes --view <tag> hidden` when another session is shown,
/// matching desktop Pulsar Agents' `ignore-size` behavior so background tablet
/// views never fight a desktop window's tmux size.
class TerminalPool {
  final int maxAgentEntries;
  final int maxShellEntries;

  // LinkedHashMap preserves insertion order; we remove+reinsert on access for LRU.
  final Map<String, PooledTerminal> _agents = {};
  final Map<String, PooledTerminal> _shells = {};

  final String _instancePrefix;
  int _tagSeq = 0;
  String? _activeAgentKey;

  TerminalPool({
    this.maxAgentEntries = 6,
    this.maxShellEntries = 4,
  }) : _instancePrefix =
            'mob${math.Random().nextInt(0xFFFFFF).toRadixString(36)}';

  String _nextViewTag() {
    _tagSeq += 1;
    return '${_instancePrefix}v$_tagSeq';
  }

  /// Acquires (or creates & connects) the pooled agent terminal for
  /// `(host, sessionName)` and marks it as the active visible view.
  ///
  /// [reconnect] attaches a dropped one again. A redraw of a terminal already
  /// open passes false: its agent may have just quit, and attaching starts it.
  PooledTerminal acquireAgent({
    required HostConfig host,
    required String sessionName,
    required PulsarTransport transport,
    bool reconnect = true,
  }) {
    final key = sessionPoolKey(host.id, sessionName);
    var entry = _agents.remove(key);

    if (entry == null) {
      final tag = _nextViewTag();
      final bridge = TerminalControllerBridge();
      entry = PooledTerminal(
        key: key,
        hostId: host.id,
        sessionName: sessionName,
        viewTag: tag,
        transport: transport,
        bridge: bridge,
      )..shown = true;
      unawaited(bridge.connect(transport, sessionName, viewTag: tag));
    } else if (reconnect &&
        entry.bridge.status == TerminalConnectionStatus.disconnected) {
      unawaited(
        entry.bridge.connect(
          transport,
          sessionName,
          viewTag: entry.viewTag,
        ),
      );
    }

    _agents[key] = entry;
    _evictIfNeeded(_agents, maxAgentEntries);
    markActiveAgent(key);
    return entry;
  }

  /// Updates `shown`/`hidden` visibility across pooled agent views.
  void markActiveAgent(String? activeKey) {
    final curr = activeKey != null ? _agents[activeKey] : null;
    if (_activeAgentKey == activeKey && (curr == null || curr.shown)) return;
    final prevKey = _activeAgentKey;
    _activeAgentKey = activeKey;

    if (prevKey != null && prevKey != activeKey) {
      final prev = _agents[prevKey];
      if (prev != null && prev.shown) {
        prev.shown = false;
        unawaited(
          prev.transport.setViewVisibility(viewTag: prev.viewTag, shown: false),
        );
      }
    }
    if (curr != null && !curr.shown) {
      curr.shown = true;
      unawaited(
        curr.transport.setViewVisibility(viewTag: curr.viewTag, shown: true),
      );
    }
  }

  /// Acquires (or creates & opens) the per-session integrated login shell PTY.
  PooledTerminal acquireShell({
    required HostConfig host,
    required String sessionName,
    required String directory,
    required PulsarTransport transport,
  }) {
    final key = shellPoolKey(host.id, sessionName);
    var entry = _shells.remove(key);

    if (entry == null) {
      final bridge = TerminalControllerBridge();
      entry = PooledTerminal(
        key: key,
        hostId: host.id,
        sessionName: sessionName,
        shellDirectory: directory,
        viewTag: '',
        transport: transport,
        bridge: bridge,
      );
      unawaited(bridge.connectShell(transport, directory));
    } else if (entry.bridge.status == TerminalConnectionStatus.disconnected) {
      unawaited(entry.bridge.connectShell(transport, directory));
    }

    _shells[key] = entry;
    _evictIfNeeded(_shells, maxShellEntries);
    return entry;
  }

  /// Forces a clean reconnect for an agent session in the pool.
  void reconnectAgent({
    required HostConfig host,
    required String sessionName,
    required PulsarTransport transport,
  }) {
    final key = sessionPoolKey(host.id, sessionName);
    final existing = _agents[key];
    if (existing != null) {
      unawaited(
        existing.bridge.connect(
          transport,
          sessionName,
          viewTag: existing.viewTag,
        ),
      );
    } else {
      acquireAgent(
        host: host,
        sessionName: sessionName,
        transport: transport,
      );
    }
  }

  /// Forces a clean reconnect for a session's integrated bottom shell.
  void reconnectShell({
    required HostConfig host,
    required String sessionName,
    required String directory,
    required PulsarTransport transport,
  }) {
    final key = shellPoolKey(host.id, sessionName);
    final existing = _shells[key];
    if (existing != null) {
      unawaited(existing.bridge.connectShell(transport, directory));
    } else {
      acquireShell(
        host: host,
        sessionName: sessionName,
        directory: directory,
        transport: transport,
      );
    }
  }

  /// Looks up a currently pooled agent entry without mutating LRU order.
  PooledTerminal? peekAgent(String hostId, String sessionName) =>
      _agents[sessionPoolKey(hostId, sessionName)];

  /// Looks up a currently pooled shell entry without mutating LRU order.
  PooledTerminal? peekShell(String hostId, String sessionName) =>
      _shells[shellPoolKey(hostId, sessionName)];

  int get agentCount => _agents.length;
  int get shellCount => _shells.length;

  /// Disposes and removes any pooled terminals for a stopped/archived session.
  void removeSession(String hostId, String sessionName) {
    final aKey = sessionPoolKey(hostId, sessionName);
    if (_activeAgentKey == aKey) _activeAgentKey = null;
    _agents.remove(aKey)?.bridge.dispose();

    final sKey = shellPoolKey(hostId, sessionName);
    _shells.remove(sKey)?.bridge.dispose();
  }

  /// Disposes and removes all pooled terminals belonging to a host.
  void removeHost(String hostId) {
    final agentKeys = _agents.entries
        .where((e) => e.value.hostId == hostId)
        .map((e) => e.key)
        .toList();
    for (final k in agentKeys) {
      if (_activeAgentKey == k) _activeAgentKey = null;
      _agents.remove(k)?.bridge.dispose();
    }

    final shellKeys = _shells.entries
        .where((e) => e.value.hostId == hostId)
        .map((e) => e.key)
        .toList();
    for (final k in shellKeys) {
      _shells.remove(k)?.bridge.dispose();
    }
  }

  /// Whether the active agent terminal has lost its stream.
  bool get activeAgentDisconnected =>
      _agents[_activeAgentKey]?.bridge.status ==
      TerminalConnectionStatus.disconnected;

  /// Reconnects the currently active agent terminal if it dropped while backgrounded.
  void reconnectActiveIfDisconnected() {
    final key = _activeAgentKey;
    if (key == null) return;
    final entry = _agents[key];
    if (entry != null &&
        entry.sessionName != null &&
        entry.bridge.status == TerminalConnectionStatus.disconnected) {
      unawaited(
        entry.bridge.connect(
          entry.transport,
          entry.sessionName!,
          viewTag: entry.viewTag,
        ),
      );
    }
  }

  void _evictIfNeeded(Map<String, PooledTerminal> map, int maxEntries) {
    while (map.length > maxEntries) {
      final oldestKey = map.keys.first;
      if (oldestKey == _activeAgentKey && map.length > 1) {
        final secondKey = map.keys.elementAt(1);
        map.remove(secondKey)?.bridge.dispose();
      } else {
        if (oldestKey == _activeAgentKey) _activeAgentKey = null;
        map.remove(oldestKey)?.bridge.dispose();
      }
    }
  }

  void dispose() {
    _activeAgentKey = null;
    for (final entry in _agents.values) {
      entry.bridge.dispose();
    }
    _agents.clear();
    for (final entry in _shells.values) {
      entry.bridge.dispose();
    }
    _shells.clear();
  }
}
