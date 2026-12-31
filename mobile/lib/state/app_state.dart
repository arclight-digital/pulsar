import 'dart:async';
import 'dart:convert';
import 'package:collection/collection.dart';
import 'package:material_ui/material_ui.dart';
import 'package:shared_preferences/shared_preferences.dart';
import '../models/pulsar_models.dart';
import '../ssh/openssh_key.dart';
import '../ssh/pulsar_client.dart';
import '../theme/pulsar_theme.dart';
import 'terminal_pool.dart';

class AppState extends ChangeNotifier {
  static const _hostsPrefsKey = 'pulsar.mobile.hosts.v1';
  static const _demoModePrefsKey = 'pulsar.mobile.demoMode.v1';
  static const _fontSizePrefsKey = 'pulsar.mobile.terminal.fontSize';
  static const _smartTypingPrefsKey = 'pulsar.mobile.terminal.smartTyping';
  static const _themeIdPrefsKey = 'pulsar.mobile.themeId';
  static const _themeModePrefsKey = 'pulsar.mobile.themeMode';
  static const _collapsedProjectsPrefsKey = 'pulsar.mobile.collapsedProjects.v1';
  static const _sidebarCompactPrefsKey = 'pulsar.mobile.sidebarCompact';
  static const _touchKeysCollapsedPrefsKey = 'pulsar.mobile.touchKeysCollapsed';
  static const _railWidthPrefsKey = 'pulsar.mobile.railWidth';
  static const _shellHeightPrefsKey = 'pulsar.mobile.shellHeight';

  final TerminalPool terminalPool = TerminalPool();

  List<HostConfig> _realHosts = [];
  bool _demoModeEnabled = false;

  /// Active single-host filter, or `null` when viewing all paired machines together.
  String? _selectedHostId;
  bool _allHostsMode = false;

  SidebarDestination? _destination;
  List<PulsarSession> _sessions = [];
  List<PulsarSession> _archivedSessions = [];
  List<PulsarMessage> _messages = [];
  final Map<String, HostConnectionState> _connectionStates = {};
  final Map<String, PulsarTransport> _clients = {};
  final Map<String, String> _pendingTerminalText = {};

  // Desktop-parity sidebar & tablet stage state
  final Set<String> _collapsedProjects = {};
  final Set<String> _shellOpenKeys = {};
  bool _sidebarCompact = false;
  bool _touchKeysCollapsed = false;
  bool _railOpen = false;
  int _railTab = 0; // 0 = Changes, 1 = Inbox
  double _railWidth = 400.0;
  double _shellHeight = 220.0;

  /// Sessions that ended and that the user chose to continue: their terminal
  /// attaches although the last list still says they ended.
  final Set<String> _resumedKeys = {};

  /// Goes up when what the lists should show changes (another machine, a
  /// stopped session). A refresh that began before that is out of date.
  int _viewEpoch = 0;
  int _refreshSeq = 0;
  int _appliedRefreshSeq = 0;

  int _loadingCount = 0;
  String? _errorMessage;
  String? _toastMessage;
  bool _toastIsError = false;
  double _terminalFontSize = 13.0;
  bool _smartTyping = true;
  String _themeId = PulsarThemeCatalog.defaultId;
  ThemeMode _themeMode = ThemeMode.system;
  Timer? _toastTimer;
  Timer? _pollTimer;

  List<HostConfig> get hosts => List.unmodifiable(
        _demoModeEnabled ? [..._realHosts, HostConfig.demo] : _realHosts,
      );
  bool get demoModeEnabled => _demoModeEnabled;
  String? get selectedHostId => _allHostsMode ? null : _selectedHostId;
  bool get allHostsMode => _allHostsMode && hosts.length > 1;
  SidebarDestination? get destination => _destination;
  List<PulsarSession> get sessions => List.unmodifiable(_sessions);
  List<PulsarSession> get archivedSessions =>
      List.unmodifiable(_archivedSessions);
  List<PulsarMessage> get messages => List.unmodifiable(_messages);
  bool get isLoading => _loadingCount > 0;
  String? get errorMessage => _errorMessage;
  String? get toastMessage => _toastMessage;
  bool get toastIsError => _toastIsError;
  double get terminalFontSize => _terminalFontSize;
  bool get smartTyping => _smartTyping;
  String get themeId => _themeId;
  PulsarThemeDefinition get activeTheme => PulsarThemeCatalog.byId(_themeId);
  ThemeMode get themeMode => _themeMode;
  ThemeMode get effectiveThemeMode => activeTheme.effectiveThemeMode(_themeMode);

  bool get sidebarCompact => _sidebarCompact;
  bool get touchKeysCollapsed => _touchKeysCollapsed;
  bool get railOpen => _railOpen;
  int get railTab => _railTab;
  double get railWidth => _railWidth;
  double get shellHeight => _shellHeight;
  Set<String> get collapsedProjects => Set.unmodifiable(_collapsedProjects);

  /// The selected host, or the first host when in unified all-hosts mode (used
  /// as the default machine for starting a new session).
  HostConfig? get selectedHost {
    final active = hosts;
    if (_selectedHostId != null) {
      final found = active.where((h) => h.id == _selectedHostId).firstOrNull;
      if (found != null) return found;
    }
    return active.firstOrNull;
  }

  HostConfig? hostById(String? id) {
    if (id == null) return null;
    return hosts.where((h) => h.id == id).firstOrNull;
  }

  HostConfig? hostForSession(PulsarSession session) =>
      hostById(session.hostId) ?? selectedHost;

  HostConfig? hostForMessage(PulsarMessage msg) =>
      hostById(msg.hostId) ?? selectedHost;

  HostConfig? hostForDestination(SidebarDestination? dest) {
    if (dest is SessionDestination) {
      return hostById(dest.hostId) ??
          hostById(findSession(dest.sessionName, hostId: dest.hostId)?.hostId) ??
          selectedHost;
    }
    return selectedHost;
  }

  PulsarSession? findSession(String name, {String? hostId}) {
    bool matches(PulsarSession s) =>
        s.name == name && (hostId == null || s.hostId == null || s.hostId == hostId);
    return _sessions.where(matches).firstOrNull ??
        _archivedSessions.where(matches).firstOrNull;
  }

  PulsarSession? get selectedSession {
    final dest = _destination;
    if (dest is! SessionDestination) return null;
    return findSession(dest.sessionName, hostId: dest.hostId);
  }

  List<PulsarSession> get waitingSessions =>
      _sessions.where((s) => s.state == SessionState.waiting).toList();

  List<PulsarMessage> get waitingMessages =>
      _messages.where((m) => m.isWaiting).toList();

  List<String> recentDirectoriesForHost(String? hostId) {
    final seen = <String>{};
    final out = <String>[];
    for (final s in [..._sessions, ..._archivedSessions]) {
      if (hostId != null && s.hostId != null && s.hostId != hostId) continue;
      final dir =
          (s.project != null && s.project!.isNotEmpty) ? s.project : s.dir;
      if (dir != null && dir.isNotEmpty && seen.add(dir)) {
        out.add(dir);
      }
    }
    return out.take(6).toList();
  }

  List<String> get recentDirectories =>
      recentDirectoriesForHost(_allHostsMode ? null : _selectedHostId);

  HostConnectionState connectionStateFor(HostConfig host) {
    if (host.isDemo) return HostConnectionState.connected;
    return _connectionStates[host.id] ?? HostConnectionState.idle;
  }

  PulsarTransport transportFor(HostConfig host) {
    return _clients.putIfAbsent(
      host.id,
      () => host.isDemo
          ? DemoPulsarClient()
          : SSHPulsarClient(
              host,
              onHostKeySeen: (key) => _saveSeenHostKey(host, key),
              onAddresses: (now, answered) =>
                  noteAddresses(host.id, now, answered: answered),
            ),
    );
  }

  void _saveSeenHostKey(HostConfig host, String fingerprint) {
    final idx = _realHosts.indexWhere((h) => h.id == host.id);
    if (idx == -1) return;
    _realHosts = [..._realHosts]
      ..[idx] = _realHosts[idx].copyWith(seenHostKey: fingerprint);
    final merged = mergeSameMachine(_realHosts);
    if (merged.length < _realHosts.length) {
      _applyMerged(merged);
      return;
    }
    notifyListeners();
    unawaited(_persistHosts());
  }

  /// A connected machine said where it can be reached now: its one entry
  /// changes, and its connection stays.
  void noteAddresses(String hostId, List<String> now, {required String answered}) {
    final idx = _realHosts.indexWhere((h) => h.id == hostId);
    if (idx == -1) return;
    final before = _realHosts[idx];
    final after = before.withAddresses(now, answered: answered);
    if (const ListEquality<String>()
        .equals(before.allAddresses, after.allAddresses)) {
      return;
    }
    _realHosts = [..._realHosts]..[idx] = after;
    final client = _clients[hostId];
    if (client is SSHPulsarClient) client.addresses = after.allAddresses;
    notifyListeners();
    unawaited(_persistHosts());
  }

  /// The machine's host key as a fingerprint, from pairing or from the first
  /// connection. Null until one is known.
  static String? _keyOf(HostConfig h) {
    final pinned = h.hostKey;
    if (pinned == null || pinned.isEmpty) return h.seenHostKey;
    return '${pinned.split(' ').first} ${OpenSSHKeyCodec.sha256Fingerprint(pinned)}';
  }

  /// The saved entry for the machine [host] is, whatever its address.
  HostConfig? savedEntryFor(HostConfig host) {
    final key = _keyOf(host);
    if (key == null) return null;
    return _realHosts
        .where((h) => _keyOf(h) == key && h.username == host.username)
        .firstOrNull;
  }

  /// One entry for each machine and user: a host key belongs to one machine,
  /// so two entries with the same one are an old address and a new one. The
  /// older entry's name and place stay, with the newer one's way in.
  static List<HostConfig> mergeSameMachine(List<HostConfig> hosts) {
    final out = <HostConfig>[];
    for (final h in hosts) {
      final key = _keyOf(h);
      final i = key == null
          ? -1
          : out.indexWhere((o) =>
              _keyOf(o) == key && o.username == h.username && o.port == h.port);
      if (i == -1) {
        out.add(h);
        continue;
      }
      final old = out[i];
      out[i] = h.copyWith(
        id: old.id,
        label: old.label,
        hostKey: h.hostKey ?? old.hostKey,
        seenHostKey: h.seenHostKey ?? old.seenHostKey,
        otherAddresses: ({...h.allAddresses, ...old.allAddresses}
              ..remove(h.hostname))
            .toList(),
      );
    }
    return out;
  }

  void _applyMerged(List<HostConfig> merged) {
    final kept = {for (final h in merged) h.id: h};
    final before = _realHosts;
    _realHosts = merged;
    for (final h in before) {
      final now = kept[h.id];
      if (now != null &&
          const ListEquality<String>()
              .equals(now.allAddresses, h.allAddresses)) {
        continue;
      }
      terminalPool.removeHost(h.id);
      _clients.remove(h.id)?.dispose();
      _connectionStates.remove(h.id);
      if (now == null && _selectedHostId == h.id) {
        _selectedHostId = savedEntryFor(h)?.id ?? hosts.firstOrNull?.id;
        _destination = null;
      }
    }
    if (hosts.length <= 1) _allHostsMode = false;
    _viewChanged();
    notifyListeners();
    unawaited(_persistHosts());
    unawaited(refresh());
  }

  /// Registers a custom transport for a host (useful in tests and custom setups).
  void registerTransport(HostConfig host, PulsarTransport transport) {
    _clients.remove(host.id)?.dispose();
    _clients[host.id] = transport;
    if (host.id == HostConfig.demo.id) {
      _demoModeEnabled = true;
    } else if (!_realHosts.any((h) => h.id == host.id)) {
      _realHosts = [..._realHosts, host];
    }
    notifyListeners();
  }

  Future<void> init() async {
    final prefs = await SharedPreferences.getInstance();
    _demoModeEnabled = prefs.getBool(_demoModePrefsKey) ?? false;
    final rawHosts = prefs.getString(_hostsPrefsKey);
    if (rawHosts != null && rawHosts.isNotEmpty) {
      try {
        _realHosts = (jsonDecode(rawHosts) as List<dynamic>)
            .whereType<Map<String, dynamic>>()
            .map(HostConfig.fromJson)
            .where((h) => !h.isDemo)
            .toList();
        final merged = mergeSameMachine(_realHosts);
        if (merged.length < _realHosts.length) {
          _realHosts = merged;
          unawaited(_persistHosts());
        }
      } catch (_) {
        _realHosts = [];
      }
    }
    _terminalFontSize =
        (prefs.getDouble(_fontSizePrefsKey) ?? 13.0).clamp(10.0, 19.0);
    _smartTyping = prefs.getBool(_smartTypingPrefsKey) ?? true;
    _themeId = PulsarThemeCatalog.byId(prefs.getString(_themeIdPrefsKey)).id;
    _themeMode = switch (prefs.getString(_themeModePrefsKey)) {
      'dark' => ThemeMode.dark,
      'light' => ThemeMode.light,
      _ => ThemeMode.system,
    };
    final collapsed = prefs.getStringList(_collapsedProjectsPrefsKey);
    if (collapsed != null) {
      _collapsedProjects
        ..clear()
        ..addAll(collapsed);
    }
    _sidebarCompact = prefs.getBool(_sidebarCompactPrefsKey) ?? false;
    _touchKeysCollapsed = prefs.getBool(_touchKeysCollapsedPrefsKey) ?? false;
    _railWidth = (prefs.getDouble(_railWidthPrefsKey) ?? 400.0).clamp(320.0, 560.0);
    _shellHeight =
        (prefs.getDouble(_shellHeightPrefsKey) ?? 220.0).clamp(140.0, 420.0);
    _selectedHostId ??= hosts.firstOrNull?.id;
    notifyListeners();
    await refresh();
    startPolling();
  }

  void startPolling() {
    _pollTimer?.cancel();
    _pollTimer = Timer.periodic(const Duration(seconds: 12), (_) {
      refresh(silent: true);
    });
  }

  void stopPolling() {
    _pollTimer?.cancel();
    _pollTimer = null;
  }

  /// Drops what belongs to machines no longer shown, and any refresh still
  /// under way for them.
  void _viewChanged() {
    _viewEpoch += 1;
    final shown = allHostsMode
        ? hosts.map((h) => h.id).toSet()
        : {if (selectedHost != null) selectedHost!.id};
    bool keep(String? hostId) => hostId == null || shown.contains(hostId);
    _sessions = _sessions.where((s) => keep(s.hostId)).toList();
    _archivedSessions = _archivedSessions.where((s) => keep(s.hostId)).toList();
    _messages = _messages.where((m) => keep(m.hostId)).toList();
  }

  void selectHost(String hostId) {
    if (hostId == HostConfig.demo.id && !_demoModeEnabled) {
      _demoModeEnabled = true;
    }
    if (!_allHostsMode && _selectedHostId == hostId) return;
    _allHostsMode = false;
    _selectedHostId = hostId;
    _destination = null;
    _errorMessage = null;
    _viewChanged();
    terminalPool.markActiveAgent(null);
    notifyListeners();
    refresh();
  }

  Future<void> setDemoMode(bool enabled) async {
    if (_demoModeEnabled == enabled) return;
    _demoModeEnabled = enabled;
    if (enabled) {
      _allHostsMode = false;
      _selectedHostId = HostConfig.demo.id;
      _destination = null;
      _errorMessage = null;
      terminalPool.markActiveAgent(null);
    } else {
      terminalPool.removeHost(HostConfig.demo.id);
      _clients.remove(HostConfig.demo.id)?.dispose();
      _connectionStates.remove(HostConfig.demo.id);
      if (hosts.length <= 1) _allHostsMode = false;
      if (_selectedHostId == HostConfig.demo.id) {
        _selectedHostId = _realHosts.firstOrNull?.id;
        _destination = null;
      }
      _errorMessage = null;
    }
    _viewChanged();
    notifyListeners();
    final prefs = await SharedPreferences.getInstance();
    await prefs.setBool(_demoModePrefsKey, enabled);
    await refresh();
  }

  void selectAllHosts() {
    if (hosts.length <= 1) return;
    if (_allHostsMode) return;
    _allHostsMode = true;
    _errorMessage = null;
    _viewChanged();
    notifyListeners();
    refresh();
  }

  void selectDestination(SidebarDestination? dest) {
    _destination = dest;
    final openKey = dest is SessionDestination
        ? sessionPoolKey(hostForDestination(dest)?.id ?? '', dest.sessionName)
        : null;
    _resumedKeys.removeWhere((k) => k != openKey);
    if (dest is SessionDestination) {
      final host = hostForDestination(dest);
      if (host != null) {
        if (!_allHostsMode && _selectedHostId != host.id) {
          _selectedHostId = host.id;
          _viewChanged();
        }
        terminalPool.markActiveAgent(sessionPoolKey(host.id, dest.sessionName));
      }
    } else {
      terminalPool.markActiveAgent(null);
    }
    notifyListeners();
  }

  bool isResumed(String hostId, String sessionName) =>
      _resumedKeys.contains(sessionPoolKey(hostId, sessionName));

  /// Continues a session that ended: its terminal attaches, which starts the
  /// agent again.
  void resumeSession(String hostId, String sessionName) {
    if (_resumedKeys.add(sessionPoolKey(hostId, sessionName))) {
      notifyListeners();
    }
  }

  // MARK: - Tablet Layout & Sidebar Preferences

  bool isProjectCollapsed(String groupKey) =>
      _collapsedProjects.contains(groupKey);

  Future<void> toggleProjectCollapsed(String groupKey) async {
    if (!_collapsedProjects.remove(groupKey)) {
      _collapsedProjects.add(groupKey);
    }
    notifyListeners();
    final prefs = await SharedPreferences.getInstance();
    await prefs.setStringList(
      _collapsedProjectsPrefsKey,
      _collapsedProjects.toList(),
    );
  }

  Future<void> setAllProjectsCollapsed(
    bool collapsed,
    Iterable<String> groupKeys,
  ) async {
    if (collapsed) {
      _collapsedProjects.addAll(groupKeys);
    } else {
      _collapsedProjects.clear();
    }
    notifyListeners();
    final prefs = await SharedPreferences.getInstance();
    await prefs.setStringList(
      _collapsedProjectsPrefsKey,
      _collapsedProjects.toList(),
    );
  }

  Future<void> setSidebarCompact(bool compact) async {
    if (_sidebarCompact == compact) return;
    _sidebarCompact = compact;
    notifyListeners();
    final prefs = await SharedPreferences.getInstance();
    await prefs.setBool(_sidebarCompactPrefsKey, compact);
  }

  Future<void> toggleSidebarCompact() => setSidebarCompact(!_sidebarCompact);

  Future<void> setTouchKeysCollapsed(bool collapsed) async {
    if (_touchKeysCollapsed == collapsed) return;
    _touchKeysCollapsed = collapsed;
    notifyListeners();
    final prefs = await SharedPreferences.getInstance();
    await prefs.setBool(_touchKeysCollapsedPrefsKey, collapsed);
  }

  Future<void> toggleTouchKeysCollapsed() =>
      setTouchKeysCollapsed(!_touchKeysCollapsed);

  void setRailOpen(bool open) {
    if (_railOpen == open) return;
    _railOpen = open;
    notifyListeners();
  }

  void setRailTab(int tab) {
    final clamped = tab.clamp(0, 1);
    if (_railTab == clamped && _railOpen) return;
    _railTab = clamped;
    _railOpen = true;
    notifyListeners();
  }

  void toggleRail({int? tab}) {
    if (tab != null) {
      if (_railOpen && _railTab == tab) {
        _railOpen = false;
      } else {
        _railTab = tab.clamp(0, 1);
        _railOpen = true;
      }
    } else {
      _railOpen = !_railOpen;
    }
    notifyListeners();
  }

  Future<void> setRailWidth(double width) async {
    final clamped = width.clamp(320.0, 560.0);
    if ((_railWidth - clamped).abs() < 0.5) return;
    _railWidth = clamped;
    notifyListeners();
    final prefs = await SharedPreferences.getInstance();
    await prefs.setDouble(_railWidthPrefsKey, clamped);
  }

  bool isShellOpen(String hostId, String sessionName) =>
      _shellOpenKeys.contains(sessionPoolKey(hostId, sessionName));

  void setShellOpen(String hostId, String sessionName, bool open) {
    final key = sessionPoolKey(hostId, sessionName);
    final changed = open ? _shellOpenKeys.add(key) : _shellOpenKeys.remove(key);
    if (changed) notifyListeners();
  }

  void toggleShell(String hostId, String sessionName) {
    final key = sessionPoolKey(hostId, sessionName);
    if (!_shellOpenKeys.remove(key)) {
      _shellOpenKeys.add(key);
    }
    notifyListeners();
  }

  Future<void> setShellHeight(double height) async {
    final clamped = height.clamp(140.0, 420.0);
    if ((_shellHeight - clamped).abs() < 0.5) return;
    _shellHeight = clamped;
    notifyListeners();
    final prefs = await SharedPreferences.getInstance();
    await prefs.setDouble(_shellHeightPrefsKey, clamped);
  }

  Future<void> setTerminalFontSize(double size) async {
    final clamped = size.clamp(10.0, 19.0);
    if (_terminalFontSize == clamped) return;
    _terminalFontSize = clamped;
    notifyListeners();
    final prefs = await SharedPreferences.getInstance();
    await prefs.setDouble(_fontSizePrefsKey, clamped);
  }

  Future<void> setSmartTyping(bool enabled) async {
    if (_smartTyping == enabled) return;
    _smartTyping = enabled;
    notifyListeners();
    final prefs = await SharedPreferences.getInstance();
    await prefs.setBool(_smartTypingPrefsKey, enabled);
  }

  Future<void> toggleSmartTyping() => setSmartTyping(!_smartTyping);

  Future<void> setThemeId(String id) async {
    final normalized = PulsarThemeCatalog.byId(id).id;
    if (_themeId == normalized) return;
    _themeId = normalized;
    notifyListeners();
    final prefs = await SharedPreferences.getInstance();
    await prefs.setString(_themeIdPrefsKey, normalized);
  }

  Future<void> setThemeMode(ThemeMode mode) async {
    if (_themeMode == mode) return;
    _themeMode = mode;
    notifyListeners();
    final prefs = await SharedPreferences.getInstance();
    final encoded = switch (mode) {
      ThemeMode.dark => 'dark',
      ThemeMode.light => 'light',
      ThemeMode.system => 'system',
    };
    await prefs.setString(_themeModePrefsKey, encoded);
  }

  Future<void> refresh({bool silent = false}) async {
    final epoch = _viewEpoch;
    final seq = ++_refreshSeq;
    // Down before the list is asked for, and still running in it: the
    // connection dropped. One that goes down later may be an agent that quit,
    // and attaching would start it again.
    final terminalWasDown = terminalPool.activeAgentDisconnected;
    final targets = allHostsMode
        ? List<HostConfig>.of(hosts)
        : [if (selectedHost != null) selectedHost!];

    if (targets.isEmpty) {
      _sessions = [];
      _archivedSessions = [];
      _messages = [];
      notifyListeners();
      return;
    }

    if (!silent) {
      _loadingCount += 1;
      _errorMessage = null;
      for (final h in targets) {
        if (!h.isDemo) {
          _connectionStates[h.id] = HostConnectionState.connecting;
        }
      }
      notifyListeners();
    }

    final collectedSessions = <PulsarSession>[];
    final collectedArchived = <PulsarSession>[];
    final collectedMessages = <PulsarMessage>[];
    String? firstError;
    final answered = <String>{};

    await Future.wait(targets.map((host) async {
      final client = transportFor(host);
      try {
        final results = await Future.wait([
          client.listSessions(),
          client.listInbox(),
        ]);
        final rawSessions = results[0] as List<PulsarSession>;
        final rawMessages = results[1] as List<PulsarMessage>;

        for (final s in rawSessions) {
          final tagged = s.copyWith(hostId: host.id, hostLabel: host.label);
          if (tagged.isArchived) {
            collectedArchived.add(tagged);
          } else {
            collectedSessions.add(tagged);
          }
        }
        for (final m in rawMessages) {
          if (!m.isDeleted) {
            collectedMessages.add(
              m.copyWith(hostId: host.id, hostLabel: host.label),
            );
          }
        }
        _connectionStates[host.id] = HostConnectionState.connected;
        answered.add(host.id);
      } catch (e) {
        final msg = describeError(e);
        _connectionStates[host.id] = HostConnectionState.failed(msg);
        firstError ??= allHostsMode ? '${host.label}: $msg' : msg;
      }
    }));

    if (!silent) _loadingCount -= 1;
    if (epoch != _viewEpoch || seq < _appliedRefreshSeq) {
      notifyListeners();
      return;
    }
    _appliedRefreshSeq = seq;

    if (answered.isNotEmpty) {
      // One missed answer says nothing about that machine's sessions, and
      // dropping them would close a terminal that is open.
      bool missed(String? hostId) =>
          hostId != null &&
          !answered.contains(hostId) &&
          targets.any((h) => h.id == hostId);
      for (final s in collectedSessions) {
        if (s.state != SessionState.ended) {
          _resumedKeys.remove(sessionPoolKey(s.hostId!, s.name));
        }
      }
      collectedSessions.addAll(_sessions.where((s) => missed(s.hostId)));
      collectedArchived.addAll(
        _archivedSessions.where((s) => missed(s.hostId)),
      );
      collectedMessages.addAll(_messages.where((m) => missed(m.hostId)));
      collectedSessions.sort((a, b) {
        final p = a.sortPriority.compareTo(b.sortPriority);
        if (p != 0) return p;
        return (b.lastActive ?? 0).compareTo(a.lastActive ?? 0);
      });
      collectedArchived.sort((a, b) => (b.archived ?? 0).compareTo(a.archived ?? 0));
      collectedMessages.sort((a, b) => b.at.compareTo(a.at));

      _sessions = collectedSessions;
      _archivedSessions = collectedArchived;
      _messages = collectedMessages;
      _errorMessage = firstError;

      final dest = _destination;
      if (dest is SessionDestination &&
          findSession(dest.sessionName, hostId: dest.hostId) == null) {
        _destination = null;
        terminalPool.markActiveAgent(null);
      } else if (terminalWasDown &&
          selectedSession != null &&
          answered.contains(selectedSession!.hostId) &&
          selectedSession!.state != SessionState.ended) {
        terminalPool.reconnectActiveIfDisconnected();
      }
    } else if (firstError != null && !silent) {
      _errorMessage = firstError;
    }

    notifyListeners();
  }

  /// An error as one line for the user.
  static String describeError(Object e) {
    final raw = e.toString().trim();
    if (raw.startsWith('Exception: ')) return raw.substring(11);
    return raw;
  }

  void showToast(String message, {bool isError = false}) {
    _toastTimer?.cancel();
    _toastMessage = message;
    _toastIsError = isError;
    notifyListeners();
    _toastTimer = Timer(Duration(milliseconds: isError ? 5000 : 2600), () {
      _toastMessage = null;
      _toastIsError = false;
      notifyListeners();
    });
  }

  void jumpToNextWaiting() {
    final waiting = waitingSessions;
    if (waiting.isEmpty) return;
    PulsarHaptics.selection();
    final dest = _destination;
    if (dest is SessionDestination) {
      final idx = waiting.indexWhere((s) =>
          s.name == dest.sessionName &&
          (dest.hostId == null || s.hostId == dest.hostId));
      if (idx != -1) {
        final next = waiting[(idx + 1) % waiting.length];
        selectDestination(SessionDestination(next.name, hostId: next.hostId));
        return;
      }
    }
    final first = waiting.first;
    selectDestination(SessionDestination(first.name, hostId: first.hostId));
  }

  String _pasteKey(String sessionName, {String? hostId}) =>
      hostId != null ? sessionPoolKey(hostId, sessionName) : sessionName;

  void queueTerminalPaste(String sessionName, String text, {String? hostId}) {
    final effectiveHostId = hostId ?? findSession(sessionName)?.hostId;
    _pendingTerminalText[_pasteKey(sessionName, hostId: effectiveHostId)] = text;
    if (effectiveHostId == null) {
      _pendingTerminalText[sessionName] = text;
    }
    _destination = SessionDestination(sessionName, hostId: effectiveHostId);
    final pasteHostId = effectiveHostId ?? selectedHost?.id;
    if (pasteHostId != null) {
      _resumedKeys.add(sessionPoolKey(pasteHostId, sessionName));
    }
    final label =
        findSession(sessionName, hostId: effectiveHostId)?.displayTitle ??
            sessionName;
    PulsarHaptics.heavy();
    showToast('Pasted into $label');
    notifyListeners();
  }

  String? consumeTerminalPaste(String sessionName, {String? hostId}) {
    if (hostId != null) {
      final exact =
          _pendingTerminalText.remove(_pasteKey(sessionName, hostId: hostId));
      if (exact != null) return exact;
    }
    return _pendingTerminalText.remove(sessionName);
  }

  // MARK: - Mutations

  Future<void> stopSession(PulsarSession session) async {
    final host = hostForSession(session);
    if (host == null) return;
    try {
      await transportFor(host).stopSession(session.name);
      // The list still says it runs. Drawn again like that, its terminal would
      // attach, and attaching starts a stopped agent again.
      _viewEpoch += 1;
      _resumedKeys.remove(sessionPoolKey(host.id, session.name));
      _sessions = [
        for (final s in _sessions)
          s.name == session.name && (s.hostId == null || s.hostId == host.id)
              ? s.copyWith(state: SessionState.ended, clearWaitingFor: true)
              : s,
      ];
      terminalPool.removeSession(host.id, session.name);
      PulsarHaptics.heavy();
      showToast('Stopped ${session.displayTitle}');
      await refresh(silent: true);
    } catch (e) {
      showToast('Could not stop ${session.displayTitle}: ${describeError(e)}', isError: true);
    }
  }

  Future<bool> archiveSession(PulsarSession session) async {
    final host = hostForSession(session);
    if (host == null) return false;
    try {
      await transportFor(host).archiveSession(session.name);
      _viewEpoch += 1;
      _resumedKeys.remove(sessionPoolKey(host.id, session.name));
      _sessions = _sessions
          .where((s) =>
              s.name != session.name ||
              (s.hostId != null && s.hostId != host.id))
          .toList();
      terminalPool.removeSession(host.id, session.name);
      _shellOpenKeys.remove(sessionPoolKey(host.id, session.name));
      PulsarHaptics.tap();
      final dest = _destination;
      if (dest is SessionDestination &&
          dest.sessionName == session.name &&
          (dest.hostId == null || dest.hostId == host.id)) {
        _destination = null;
      }
      showToast('Archived ${session.displayTitle}');
      await refresh(silent: true);
      return true;
    } catch (e) {
      showToast('Could not archive ${session.displayTitle}: ${describeError(e)}', isError: true);
      return false;
    }
  }

  Future<void> unarchiveSession(PulsarSession session) async {
    final host = hostForSession(session);
    if (host == null) return;
    try {
      await transportFor(host).unarchiveSession(session.name);
      PulsarHaptics.tap();
      showToast('Restored ${session.displayTitle}');
      await refresh(silent: true);
    } catch (e) {
      showToast('Could not restore ${session.displayTitle}: ${describeError(e)}', isError: true);
    }
  }

  Future<void> renameSession(PulsarSession session, String title) async {
    final host = hostForSession(session);
    if (host == null) return;
    try {
      await transportFor(host).renameSession(session.name, title);
      PulsarHaptics.heavy();
      showToast(title.isEmpty ? 'Reset session title' : 'Renamed to $title');
      await refresh(silent: true);
    } catch (e) {
      showToast('Could not rename ${session.displayTitle}: ${describeError(e)}', isError: true);
    }
  }

  Future<bool> revertFile({
    required HostConfig host,
    required PulsarSession session,
    required String path,
  }) async {
    try {
      await transportFor(host).revertFile(session: session.name, path: path);
      PulsarHaptics.heavy();
      final fileName = path.split('/').last;
      showToast('Reverted $fileName');
      await refresh(silent: true);
      return true;
    } catch (e) {
      showToast('Could not revert file: ${describeError(e)}', isError: true);
      return false;
    }
  }

  Future<void> markMessagesRead(
    List<String> ids, {
    required bool read,
    HostConfig? hostOverride,
  }) async {
    if (ids.isEmpty) return;
    final byHost = _groupMessageIdsByHost(ids, hostOverride: hostOverride);
    try {
      await Future.wait(byHost.entries.map((entry) =>
          transportFor(entry.key).markMessagesRead(entry.value, read: read)));
      PulsarHaptics.tap();
      await refresh(silent: true);
    } catch (e) {
      showToast('Could not update the Inbox: ${describeError(e)}', isError: true);
    }
  }

  Future<void> deleteMessages(
    List<String> ids, {
    HostConfig? hostOverride,
  }) async {
    if (ids.isEmpty) return;
    final byHost = _groupMessageIdsByHost(ids, hostOverride: hostOverride);
    try {
      await Future.wait(byHost.entries
          .map((entry) => transportFor(entry.key).deleteMessages(entry.value)));
      PulsarHaptics.tap();
      showToast(
        ids.length == 1 ? 'Moved to Trash' : 'Moved ${ids.length} to Trash',
      );
      await refresh(silent: true);
    } catch (e) {
      showToast('Could not delete from the Inbox: ${describeError(e)}', isError: true);
    }
  }

  Map<HostConfig, List<String>> _groupMessageIdsByHost(
    List<String> ids, {
    HostConfig? hostOverride,
  }) {
    if (hostOverride != null) return {hostOverride: ids};
    final out = <HostConfig, List<String>>{};
    for (final id in ids) {
      final msg = _messages.where((m) => m.id == id).firstOrNull;
      final host = (msg != null ? hostForMessage(msg) : null) ?? selectedHost;
      if (host != null) {
        out.putIfAbsent(host, () => []).add(id);
      }
    }
    return out;
  }

  /// Whether the message was taken and is on its way into the prompt.
  Future<bool> takeAndPasteMessage(PulsarMessage msg) async {
    final host = hostForMessage(msg);
    if (host == null) return false;
    try {
      final formatted = await transportFor(host).takeMessage(
        session: msg.to,
        id: msg.id,
      );
      final payload = formatted.trim().isEmpty ? msg.text : formatted;
      queueTerminalPaste(msg.to, payload, hostId: host.id);
      await refresh(silent: true);
      return true;
    } catch (e) {
      showToast('Could not paste the message: ${describeError(e)}', isError: true);
      return false;
    }
  }

  // MARK: - Host Management

  Future<void> saveHost(HostConfig host, {bool refreshNow = true}) async {
    if (host.isDemo) {
      await setDemoMode(true);
      return;
    }
    final idx = _realHosts.indexWhere((h) => h.id == host.id);
    if (idx != -1) {
      _realHosts[idx] = host;
    } else {
      _realHosts = [..._realHosts, host];
    }
    var disabledDemo = false;
    if (_demoModeEnabled) {
      _demoModeEnabled = false;
      disabledDemo = true;
      terminalPool.removeHost(HostConfig.demo.id);
      _clients.remove(HostConfig.demo.id)?.dispose();
      _connectionStates.remove(HostConfig.demo.id);
    }
    terminalPool.removeHost(host.id);
    _clients.remove(host.id)?.dispose();
    _connectionStates[host.id] = HostConnectionState.idle;
    _selectedHostId = host.id;
    if (hosts.length <= 1) _allHostsMode = false;
    _destination = null;
    _viewChanged();
    notifyListeners();
    await _persistHosts();
    if (disabledDemo) {
      final prefs = await SharedPreferences.getInstance();
      await prefs.setBool(_demoModePrefsKey, false);
    }
    if (refreshNow) {
      await refresh();
    }
  }

  Future<void> deleteHost(HostConfig host) async {
    if (host.isDemo) {
      await setDemoMode(false);
      return;
    }
    _realHosts = _realHosts.where((h) => h.id != host.id).toList();
    terminalPool.removeHost(host.id);
    _clients.remove(host.id)?.dispose();
    _connectionStates.remove(host.id);
    if (hosts.length <= 1) _allHostsMode = false;
    if (_selectedHostId == host.id) {
      _selectedHostId = hosts.firstOrNull?.id;
      _destination = null;
    }
    _viewChanged();
    notifyListeners();
    await _persistHosts();
    await refresh();
  }

  Future<void> _persistHosts() async {
    final prefs = await SharedPreferences.getInstance();
    await prefs.setString(
      _hostsPrefsKey,
      jsonEncode(_realHosts.map((h) => h.toJson()).toList()),
    );
  }

  @override
  void dispose() {
    _toastTimer?.cancel();
    _pollTimer?.cancel();
    terminalPool.dispose();
    for (final c in _clients.values) {
      c.dispose();
    }
    super.dispose();
  }
}
