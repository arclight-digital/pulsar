import 'dart:async';
import 'dart:convert';
import 'package:collection/collection.dart';
import 'package:flutter/material.dart';
import 'package:shared_preferences/shared_preferences.dart';
import '../models/pulsar_models.dart';
import '../ssh/pulsar_client.dart';
import '../theme/pulsar_theme.dart';

class AppState extends ChangeNotifier {
  static const _hostsPrefsKey = 'pulsar.mobile.hosts.v1';
  static const _fontSizePrefsKey = 'pulsar.mobile.terminal.fontSize';
  static const _themeModePrefsKey = 'pulsar.mobile.themeMode';

  List<HostConfig> _hosts = [HostConfig.demo];
  String? _selectedHostId;
  SidebarDestination? _destination;
  List<PulsarSession> _sessions = [];
  List<PulsarSession> _archivedSessions = [];
  List<PulsarMessage> _messages = [];
  final Map<String, HostConnectionState> _connectionStates = {};
  final Map<String, PulsarTransport> _clients = {};
  final Map<String, String> _pendingTerminalText = {};

  bool _isLoading = false;
  String? _errorMessage;
  String? _toastMessage;
  bool _toastIsError = false;
  double _terminalFontSize = 13.0;
  ThemeMode _themeMode = ThemeMode.system;
  Timer? _toastTimer;
  Timer? _pollTimer;

  List<HostConfig> get hosts => List.unmodifiable(_hosts);
  String? get selectedHostId => _selectedHostId;
  SidebarDestination? get destination => _destination;
  List<PulsarSession> get sessions => List.unmodifiable(_sessions);
  List<PulsarSession> get archivedSessions => List.unmodifiable(_archivedSessions);
  List<PulsarMessage> get messages => List.unmodifiable(_messages);
  bool get isLoading => _isLoading;
  String? get errorMessage => _errorMessage;
  String? get toastMessage => _toastMessage;
  bool get toastIsError => _toastIsError;
  double get terminalFontSize => _terminalFontSize;
  ThemeMode get themeMode => _themeMode;

  HostConfig? get selectedHost =>
      _hosts.where((h) => h.id == _selectedHostId).firstOrNull;

  PulsarSession? get selectedSession {
    final dest = _destination;
    if (dest is! SessionDestination) return null;
    return _sessions.where((s) => s.name == dest.sessionName).firstOrNull ??
        _archivedSessions.where((s) => s.name == dest.sessionName).firstOrNull;
  }

  List<PulsarSession> get waitingSessions =>
      _sessions.where((s) => s.state == SessionState.waiting).toList();

  List<PulsarMessage> get waitingMessages =>
      _messages.where((m) => m.isWaiting).toList();

  List<String> get recentDirectories {
    final seen = <String>{};
    final out = <String>[];
    for (final s in [..._sessions, ..._archivedSessions]) {
      final dir = (s.project != null && s.project!.isNotEmpty) ? s.project : s.dir;
      if (dir != null && dir.isNotEmpty && seen.add(dir)) {
        out.add(dir);
      }
    }
    return out.take(6).toList();
  }

  HostConnectionState connectionStateFor(HostConfig host) {
    if (host.isDemo) return HostConnectionState.connected;
    return _connectionStates[host.id] ?? HostConnectionState.idle;
  }

  PulsarTransport transportFor(HostConfig host) {
    return _clients.putIfAbsent(
      host.id,
      () => host.isDemo ? DemoPulsarClient() : SSHPulsarClient(host),
    );
  }

  Future<void> init() async {
    final prefs = await SharedPreferences.getInstance();
    final rawHosts = prefs.getString(_hostsPrefsKey);
    if (rawHosts != null && rawHosts.isNotEmpty) {
      try {
        final list = (jsonDecode(rawHosts) as List<dynamic>)
            .whereType<Map<String, dynamic>>()
            .map(HostConfig.fromJson)
            .toList();
        if (list.isNotEmpty) _hosts = list;
      } catch (_) {
        _hosts = [HostConfig.demo];
      }
    }
    _terminalFontSize = (prefs.getDouble(_fontSizePrefsKey) ?? 13.0).clamp(10.0, 19.0);
    _themeMode = switch (prefs.getString(_themeModePrefsKey)) {
      'dark' => ThemeMode.dark,
      'light' => ThemeMode.light,
      _ => ThemeMode.system,
    };
    _selectedHostId ??= _hosts.first.id;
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

  void selectHost(String hostId) {
    if (_selectedHostId == hostId) return;
    _selectedHostId = hostId;
    _destination = null;
    _errorMessage = null;
    notifyListeners();
    refresh();
  }

  void selectDestination(SidebarDestination? dest) {
    _destination = dest;
    notifyListeners();
  }

  Future<void> setTerminalFontSize(double size) async {
    final clamped = size.clamp(10.0, 19.0);
    if (_terminalFontSize == clamped) return;
    _terminalFontSize = clamped;
    notifyListeners();
    final prefs = await SharedPreferences.getInstance();
    await prefs.setDouble(_fontSizePrefsKey, clamped);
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
    final host = selectedHost;
    if (host == null) {
      _sessions = [];
      _archivedSessions = [];
      _messages = [];
      notifyListeners();
      return;
    }

    if (!silent) {
      _isLoading = true;
      _errorMessage = null;
      if (!host.isDemo) {
        _connectionStates[host.id] = HostConnectionState.connecting;
      }
      notifyListeners();
    }

    final client = transportFor(host);
    try {
      final results = await Future.wait([
        client.listSessions(),
        client.listInbox(),
      ]);
      final allSessions = results[0] as List<PulsarSession>;
      final allMessages = results[1] as List<PulsarMessage>;

      _sessions = allSessions.where((s) => !s.isArchived).toList()
        ..sort((a, b) {
          final p = a.sortPriority.compareTo(b.sortPriority);
          if (p != 0) return p;
          return (b.lastActive ?? 0).compareTo(a.lastActive ?? 0);
        });

      _archivedSessions = allSessions.where((s) => s.isArchived).toList()
        ..sort((a, b) => (b.archived ?? 0).compareTo(a.archived ?? 0));

      _messages = allMessages.where((m) => !m.isDeleted).toList()
        ..sort((a, b) => b.at.compareTo(a.at));

      _connectionStates[host.id] = HostConnectionState.connected;
      _errorMessage = null;

      final dest = _destination;
      if (dest is SessionDestination &&
          !allSessions.any((s) => s.name == dest.sessionName)) {
        _destination = null;
      }
    } catch (e) {
      final msg = _formatError(e);
      _connectionStates[host.id] = HostConnectionState.failed(msg);
      if (!silent) {
        _errorMessage = msg;
      }
    } finally {
      if (!silent) _isLoading = false;
      notifyListeners();
    }
  }

  static String _formatError(Object e) {
    final raw = e.toString().trim();
    if (raw.startsWith('Exception: ')) return raw.substring(11);
    return raw;
  }

  void showToast(String message, {bool isError = false}) {
    _toastTimer?.cancel();
    _toastMessage = message;
    _toastIsError = isError;
    notifyListeners();
    _toastTimer = Timer(const Duration(milliseconds: 2600), () {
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
      final idx = waiting.indexWhere((s) => s.name == dest.sessionName);
      if (idx != -1) {
        _destination = SessionDestination(waiting[(idx + 1) % waiting.length].name);
        notifyListeners();
        return;
      }
    }
    _destination = SessionDestination(waiting.first.name);
    notifyListeners();
  }

  void queueTerminalPaste(String sessionName, String text) {
    _pendingTerminalText[sessionName] = text;
    _destination = SessionDestination(sessionName);
    final label = _sessions
            .where((s) => s.name == sessionName)
            .firstOrNull
            ?.displayTitle ??
        sessionName;
    PulsarHaptics.heavy();
    showToast('Pasted into $label');
    notifyListeners();
  }

  String? consumeTerminalPaste(String sessionName) {
    return _pendingTerminalText.remove(sessionName);
  }

  bool hasPendingPaste(String sessionName) =>
      _pendingTerminalText.containsKey(sessionName);

  // MARK: - Mutations

  Future<void> stopSession(PulsarSession session) async {
    final host = selectedHost;
    if (host == null) return;
    try {
      await transportFor(host).stopSession(session.name);
      PulsarHaptics.heavy();
      showToast('Stopped ${session.displayTitle}');
      await refresh(silent: true);
    } catch (e) {
      _errorMessage = e.toString();
      notifyListeners();
    }
  }

  Future<void> archiveSession(PulsarSession session) async {
    final host = selectedHost;
    if (host == null) return;
    try {
      await transportFor(host).archiveSession(session.name);
      PulsarHaptics.tap();
      final dest = _destination;
      if (dest is SessionDestination && dest.sessionName == session.name) {
        _destination = null;
      }
      showToast('Archived ${session.displayTitle}');
      await refresh(silent: true);
    } catch (e) {
      _errorMessage = e.toString();
      notifyListeners();
    }
  }

  Future<void> unarchiveSession(PulsarSession session) async {
    final host = selectedHost;
    if (host == null) return;
    try {
      await transportFor(host).unarchiveSession(session.name);
      PulsarHaptics.tap();
      showToast('Restored ${session.displayTitle}');
      await refresh(silent: true);
    } catch (e) {
      _errorMessage = e.toString();
      notifyListeners();
    }
  }

  Future<void> renameSession(PulsarSession session, String title) async {
    final host = selectedHost;
    if (host == null) return;
    try {
      await transportFor(host).renameSession(session.name, title);
      PulsarHaptics.heavy();
      showToast(title.isEmpty ? 'Reset session title' : 'Renamed to $title');
      await refresh(silent: true);
    } catch (e) {
      _errorMessage = _formatError(e);
      notifyListeners();
    }
  }

  Future<void> markMessagesRead(List<String> ids, {required bool read}) async {
    final host = selectedHost;
    if (host == null || ids.isEmpty) return;
    try {
      await transportFor(host).markMessagesRead(ids, read: read);
      PulsarHaptics.tap();
      await refresh(silent: true);
    } catch (e) {
      _errorMessage = e.toString();
      notifyListeners();
    }
  }

  Future<void> deleteMessages(List<String> ids) async {
    final host = selectedHost;
    if (host == null || ids.isEmpty) return;
    try {
      await transportFor(host).deleteMessages(ids);
      PulsarHaptics.tap();
      showToast(ids.length == 1 ? 'Moved to Trash' : 'Moved ${ids.length} to Trash');
      await refresh(silent: true);
    } catch (e) {
      _errorMessage = e.toString();
      notifyListeners();
    }
  }

  Future<void> takeAndPasteMessage(PulsarMessage msg) async {
    final host = selectedHost;
    if (host == null) return;
    try {
      final formatted = await transportFor(host).takeMessage(
        session: msg.to,
        id: msg.id,
      );
      final payload = formatted.trim().isEmpty ? msg.text : formatted;
      queueTerminalPaste(msg.to, payload);
      await refresh(silent: true);
    } catch (e) {
      _errorMessage = e.toString();
      notifyListeners();
    }
  }

  // MARK: - Host Management

  Future<void> saveHost(HostConfig host) async {
    final idx = _hosts.indexWhere((h) => h.id == host.id);
    if (idx != -1) {
      _hosts[idx] = host;
    } else {
      _hosts = [..._hosts, host];
    }
    _clients.remove(host.id)?.dispose();
    _connectionStates[host.id] = HostConnectionState.idle;
    _selectedHostId = host.id;
    _destination = null;
    notifyListeners();
    await _persistHosts();
    await refresh();
  }

  Future<void> deleteHost(HostConfig host) async {
    if (host.isDemo) return;
    _hosts = _hosts.where((h) => h.id != host.id).toList();
    _clients.remove(host.id)?.dispose();
    _connectionStates.remove(host.id);
    if (_selectedHostId == host.id) {
      _selectedHostId = _hosts.firstOrNull?.id;
      _destination = null;
    }
    notifyListeners();
    await _persistHosts();
    await refresh();
  }

  Future<void> _persistHosts() async {
    final prefs = await SharedPreferences.getInstance();
    await prefs.setString(
      _hostsPrefsKey,
      jsonEncode(_hosts.map((h) => h.toJson()).toList()),
    );
  }

  @override
  void dispose() {
    _toastTimer?.cancel();
    _pollTimer?.cancel();
    for (final c in _clients.values) {
      c.dispose();
    }
    super.dispose();
  }
}
