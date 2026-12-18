// Core data models matching `pulsar agent sessions --json`,
// `pulsar agent inbox --everyone --json`, and `pulsar agent diff <session>`.

class HostConfig {
  final String id;
  final String label;
  final String hostname;
  final int port;
  final String username;
  final String keyId;
  final bool isDemo;

  /// Pinned SSH host key ("ssh-ed25519 AAAA..."), set by QR pairing.
  final String? hostKey;

  /// Fallback addresses from the pairing code (LAN, .local, Tailscale).
  final List<String> otherAddresses;

  const HostConfig({
    required this.id,
    required this.label,
    required this.hostname,
    this.port = 22,
    required this.username,
    this.keyId = 'pulsar-default-ed25519',
    this.isDemo = false,
    this.hostKey,
    this.otherAddresses = const [],
  });

  static const HostConfig demo = HostConfig(
    id: '00000000-0000-0000-0000-000000000001',
    label: 'Demo machine',
    hostname: 'demo.pulsar.local',
    port: 22,
    username: 'demo',
    isDemo: true,
  );

  List<String> get allAddresses => [hostname, ...otherAddresses];

  HostConfig copyWith({
    String? id,
    String? label,
    String? hostname,
    int? port,
    String? username,
    String? keyId,
    bool? isDemo,
    String? hostKey,
    bool clearHostKey = false,
    List<String>? otherAddresses,
  }) {
    return HostConfig(
      id: id ?? this.id,
      label: label ?? this.label,
      hostname: hostname ?? this.hostname,
      port: port ?? this.port,
      username: username ?? this.username,
      keyId: keyId ?? this.keyId,
      isDemo: isDemo ?? this.isDemo,
      hostKey: clearHostKey ? null : (hostKey ?? this.hostKey),
      otherAddresses: otherAddresses ?? this.otherAddresses,
    );
  }

  Map<String, dynamic> toJson() => {
        'id': id,
        'label': label,
        'hostname': hostname,
        'port': port,
        'username': username,
        'keyID': keyId,
        'isDemo': isDemo,
        if (hostKey != null) 'hostKey': hostKey,
        if (otherAddresses.isNotEmpty) 'otherAddresses': otherAddresses,
      };

  factory HostConfig.fromJson(Map<String, dynamic> json) {
    return HostConfig(
      id: json['id'] as String? ?? DateTime.now().microsecondsSinceEpoch.toString(),
      label: json['label'] as String? ?? 'Pulsar',
      hostname: json['hostname'] as String? ?? '',
      port: (json['port'] as num?)?.toInt() ?? 22,
      username: json['username'] as String? ?? '',
      keyId: json['keyID'] as String? ?? 'pulsar-default-ed25519',
      isDemo: json['isDemo'] as bool? ?? false,
      hostKey: json['hostKey'] as String?,
      otherAddresses: (json['otherAddresses'] as List<dynamic>?)
              ?.whereType<String>()
              .toList() ??
          const [],
    );
  }
}

enum HostConnectionStatus { idle, connecting, connected, failed }

class HostConnectionState {
  final HostConnectionStatus status;
  final String? error;

  const HostConnectionState._(this.status, [this.error]);

  static const idle = HostConnectionState._(HostConnectionStatus.idle);
  static const connecting = HostConnectionState._(HostConnectionStatus.connecting);
  static const connected = HostConnectionState._(HostConnectionStatus.connected);
  factory HostConnectionState.failed(String message) =>
      HostConnectionState._(HostConnectionStatus.failed, message);
}

sealed class SidebarDestination {
  const SidebarDestination();
}

final class InboxDestination extends SidebarDestination {
  const InboxDestination();

  @override
  bool operator ==(Object other) => other is InboxDestination;

  @override
  int get hashCode => 1;
}

final class SessionDestination extends SidebarDestination {
  final String sessionName;
  final String? hostId;

  const SessionDestination(this.sessionName, {this.hostId});

  @override
  bool operator ==(Object other) =>
      other is SessionDestination &&
      other.sessionName == sessionName &&
      other.hostId == hostId;

  @override
  int get hashCode => Object.hash(sessionName, hostId);
}

final class LauncherDestination extends SidebarDestination {
  const LauncherDestination();

  @override
  bool operator ==(Object other) => other is LauncherDestination;

  @override
  int get hashCode => 2;
}

// MARK: - Session Usage & Session

class SessionUsage {
  final double? context;
  final String? model;
  final String? mode;

  const SessionUsage({this.context, this.model, this.mode});

  factory SessionUsage.fromJson(Map<String, dynamic> json) {
    final rawMode = json['mode'];
    String? parsedMode;
    if (rawMode is String) {
      parsedMode = rawMode;
    } else if (rawMode is Map<String, dynamic>) {
      final approval = rawMode['approval'] as String?;
      final sandbox = rawMode['sandbox'] as String?;
      final parts = [
        if (approval != null && approval.isNotEmpty) approval,
        if (sandbox != null && sandbox.isNotEmpty) sandbox,
      ];
      if (parts.isNotEmpty) parsedMode = parts.join(' · ');
    }
    return SessionUsage(
      context: (json['context'] as num?)?.toDouble(),
      model: json['model'] as String?,
      mode: parsedMode,
    );
  }

  /// Concise model name matching desktop Pulsar Agents' `logic::model_name`
  /// (e.g. `claude-opus-4-6` -> `Opus 4.6`, `claude-opus-4` -> `Opus 4`).
  String? get shortModelName {
    final m = model?.trim();
    if (m == null || m.isEmpty) return null;
    final minor = RegExp(r'^claude-([a-z]+)-(\d+)-(\d+)').firstMatch(m);
    if (minor != null) {
      final family = minor.group(1)!;
      final cap = family[0].toUpperCase() + family.substring(1);
      return '$cap ${minor.group(2)}.${minor.group(3)}';
    }
    final major = RegExp(r'^claude-([a-z]+)-(\d+)(?:$|-)').firstMatch(m);
    if (major != null) {
      final family = major.group(1)!;
      final cap = family[0].toUpperCase() + family.substring(1);
      return '$cap ${major.group(2)}';
    }
    return m;
  }

  /// Human-readable permission mode matching desktop Pulsar Agents'
  /// `pulsar_gui::mode_label`, with `warn = true` when the agent never asks.
  ({String label, bool warn})? get modeInfo {
    final m = mode?.trim();
    if (m == null || m.isEmpty) return null;
    switch (m) {
      case 'default':
        return (label: 'Asks first', warn: false);
      case 'acceptEdits':
        return (label: 'Edits without asking', warn: false);
      case 'plan':
        return (label: 'Plan only', warn: false);
      case 'auto':
        return (label: 'Auto', warn: false);
      case 'bypassPermissions':
      case 'dontAsk':
        return (label: 'Never asks', warn: true);
      default:
        final lower = m.toLowerCase();
        final warn = lower.contains('never') ||
            lower.contains('danger') ||
            lower.contains('bypass');
        return (label: m, warn: warn);
    }
  }

  double? get contextWindow {
    final m = model?.toLowerCase() ?? '';
    if (m.isEmpty) return null;
    if (m.contains('1m') || m.contains('gemini')) return 1000000;
    if (m.contains('codex') || m.contains('gpt-5') || m.contains('o3')) {
      return 272000;
    }
    return 200000;
  }

  double? get contextPercent {
    final c = context;
    final w = contextWindow;
    if (c == null || c <= 0 || w == null || w <= 0) return null;
    final pct = (c / w) * 100.0;
    return pct > 100.0 ? 100.0 : pct;
  }

  String? get formattedContext {
    final c = context;
    if (c == null || c <= 0) return null;
    return _formatTokens(c);
  }

  String? get formattedContextWindow {
    final w = contextWindow;
    if (w == null || w <= 0) return null;
    return _formatTokens(w);
  }

  static String _formatTokens(double n) {
    if (n >= 1000000) {
      return n % 1000000 == 0
          ? '${(n / 1000000).round()}M'
          : '${(n / 1000000).toStringAsFixed(1)}M';
    }
    if (n >= 1000) return '${(n / 1000).round()}k';
    return '${n.round()}';
  }
}

enum SessionState {
  running,
  waiting,
  ended;

  static SessionState parse(String? raw) {
    switch (raw) {
      case 'running':
        return SessionState.running;
      case 'waiting':
        return SessionState.waiting;
      default:
        return SessionState.ended;
    }
  }
}

class PulsarSession {
  final String name;
  final String? agent;
  final SessionState state;
  final String? waitingFor;
  final int? started;
  final String? dir;
  final String? worktreeOf;
  final String? conversation;
  final int snapshots;
  final SessionUsage? usage;
  final int? archived;
  final String? title;
  final int? lastActive;
  final String? project;
  final int? exited;
  final String? sandbox;
  final String? icon;
  final String? account;
  final int staged;
  final String? hostId;
  final String? hostLabel;

  const PulsarSession({
    required this.name,
    this.agent,
    required this.state,
    this.waitingFor,
    this.started,
    this.dir,
    this.worktreeOf,
    this.conversation,
    this.snapshots = 0,
    this.usage,
    this.archived,
    this.title,
    this.lastActive,
    this.project,
    this.exited,
    this.sandbox,
    this.icon,
    this.account,
    this.staged = 0,
    this.hostId,
    this.hostLabel,
  });

  factory PulsarSession.fromJson(Map<String, dynamic> json) {
    final usageRaw = json['usage'];
    return PulsarSession(
      name: json['name'] as String? ?? '',
      agent: json['agent'] as String?,
      state: SessionState.parse(json['state'] as String?),
      waitingFor: json['waiting_for'] as String?,
      started: (json['started'] as num?)?.toInt(),
      dir: json['dir'] as String?,
      worktreeOf: json['worktree_of'] as String?,
      conversation: json['conversation'] as String?,
      snapshots: (json['snapshots'] as num?)?.toInt() ?? 0,
      usage: usageRaw is Map<String, dynamic>
          ? SessionUsage.fromJson(usageRaw)
          : null,
      archived: (json['archived'] as num?)?.toInt(),
      title: json['title'] as String?,
      lastActive: (json['last_active'] as num?)?.toInt(),
      project: json['project'] as String?,
      exited: (json['exited'] as num?)?.toInt(),
      sandbox: json['sandbox'] as String?,
      icon: json['icon'] as String?,
      account: json['account'] as String?,
      staged: (json['staged'] as num?)?.toInt() ?? 0,
    );
  }

  String get displayTitle =>
      (title != null && title!.isNotEmpty) ? title! : name;

  String get iconSeed => (icon != null && icon!.isNotEmpty) ? icon! : name;

  String get projectName {
    final raw = (project != null && project!.isNotEmpty)
        ? project!
        : (dir ?? '');
    if (raw.isEmpty) return 'Other';
    final trimmed = raw.endsWith('/') && raw.length > 1
        ? raw.substring(0, raw.length - 1)
        : raw;
    final parts = trimmed.split('/').where((p) => p.isNotEmpty).toList();
    return parts.isEmpty ? 'Other' : parts.last;
  }

  DateTime? get lastActiveDate => lastActive != null
      ? DateTime.fromMillisecondsSinceEpoch(lastActive! * 1000)
      : null;

  bool get isArchived => archived != null;
  bool get isWorktree => worktreeOf != null && worktreeOf!.isNotEmpty;
  bool get isSandboxed => sandbox == 'on';

  String get statusPhrase {
    switch (state) {
      case SessionState.waiting:
        return waitingFor == 'Notification' ? 'Needs you' : 'Your turn';
      case SessionState.running:
        return 'Working';
      case SessionState.ended:
        return 'Stopped';
    }
  }

  int get sortPriority {
    switch (state) {
      case SessionState.waiting:
        return 0;
      case SessionState.running:
        return 1;
      case SessionState.ended:
        return 2;
    }
  }

  PulsarSession copyWith({
    SessionState? state,
    String? waitingFor,
    bool clearWaitingFor = false,
    int? archived,
    bool clearArchived = false,
    String? title,
    bool clearTitle = false,
    int? lastActive,
    int? exited,
    bool clearExited = false,
    int? staged,
    int? snapshots,
    SessionUsage? usage,
    String? hostId,
    String? hostLabel,
  }) {
    return PulsarSession(
      name: name,
      agent: agent,
      state: state ?? this.state,
      waitingFor: clearWaitingFor ? null : (waitingFor ?? this.waitingFor),
      started: started,
      dir: dir,
      worktreeOf: worktreeOf,
      conversation: conversation,
      snapshots: snapshots ?? this.snapshots,
      usage: usage ?? this.usage,
      archived: clearArchived ? null : (archived ?? this.archived),
      title: clearTitle ? null : (title ?? this.title),
      lastActive: lastActive ?? this.lastActive,
      project: project,
      exited: clearExited ? null : (exited ?? this.exited),
      sandbox: sandbox,
      icon: icon,
      account: account,
      staged: staged ?? this.staged,
      hostId: hostId ?? this.hostId,
      hostLabel: hostLabel ?? this.hostLabel,
    );
  }
}

// MARK: - Inbox Messages

class PulsarMessage {
  final String id;
  final int at;
  final String from;
  final String to;
  final String text;
  final String? re;
  final String? job;
  final bool? auto;
  final bool? announce;
  final bool read;
  final int? deleted;
  final String? hostId;
  final String? hostLabel;

  const PulsarMessage({
    required this.id,
    required this.at,
    required this.from,
    required this.to,
    required this.text,
    this.re,
    this.job,
    this.auto,
    this.announce,
    required this.read,
    this.deleted,
    this.hostId,
    this.hostLabel,
  });

  factory PulsarMessage.fromJson(Map<String, dynamic> json) {
    return PulsarMessage(
      id: json['id'] as String? ?? '',
      at: (json['at'] as num?)?.toInt() ?? 0,
      from: json['from'] as String? ?? '',
      to: json['to'] as String? ?? '',
      text: json['text'] as String? ?? '',
      re: json['re'] as String?,
      job: json['job'] as String?,
      auto: json['auto'] as bool?,
      announce: json['announce'] as bool?,
      read: json['read'] as bool? ?? false,
      deleted: (json['deleted'] as num?)?.toInt(),
    );
  }

  DateTime get date => DateTime.fromMillisecondsSinceEpoch(at * 1000);
  bool get isDeleted => deleted != null;
  bool get isWaiting => !read && !isDeleted;
  String get senderLabel => from.isEmpty ? 'you' : from;

  PulsarMessage copyWith({
    bool? read,
    int? deleted,
    String? hostId,
    String? hostLabel,
  }) {
    return PulsarMessage(
      id: id,
      at: at,
      from: from,
      to: to,
      text: text,
      re: re,
      job: job,
      auto: auto,
      announce: announce,
      read: read ?? this.read,
      deleted: deleted ?? this.deleted,
      hostId: hostId ?? this.hostId,
      hostLabel: hostLabel ?? this.hostLabel,
    );
  }
}

// MARK: - Unified Diff Parser

enum DiffLineKind { context, added, removed }

class DiffLine {
  final String id;
  final DiffLineKind kind;
  final int? oldLine;
  final int? newLine;
  final String text;

  const DiffLine({
    required this.id,
    required this.kind,
    this.oldLine,
    this.newLine,
    required this.text,
  });
}

class DiffHunk {
  final String id;
  final String header;
  final List<DiffLine> lines;

  const DiffHunk({
    required this.id,
    required this.header,
    required this.lines,
  });
}

class DiffFile {
  final String id;
  final String path;
  final List<DiffHunk> hunks;

  const DiffFile({
    required this.id,
    required this.path,
    required this.hunks,
  });

  String get fileName {
    final idx = path.lastIndexOf('/');
    return idx == -1 ? path : path.substring(idx + 1);
  }

  String get directoryPath {
    final idx = path.lastIndexOf('/');
    return idx == -1 ? '' : path.substring(0, idx);
  }

  int get additions => hunks
      .expand((h) => h.lines)
      .where((l) => l.kind == DiffLineKind.added)
      .length;

  int get deletions => hunks
      .expand((h) => h.lines)
      .where((l) => l.kind == DiffLineKind.removed)
      .length;
}

abstract final class UnifiedDiffParser {
  static List<DiffFile> parse(String raw) {
    final files = <DiffFile>[];
    String? currentPath;
    var currentHunks = <DiffHunk>[];
    String? currentHunkHeader;
    var currentLines = <DiffLine>[];
    var oldNum = 0;
    var newNum = 0;
    var lineIndex = 0;

    void flushHunk() {
      if (currentHunkHeader != null) {
        currentHunks.add(DiffHunk(
          id: '${currentPath ?? ''}-${currentHunks.length}',
          header: currentHunkHeader!,
          lines: currentLines,
        ));
      }
      currentHunkHeader = null;
      currentLines = <DiffLine>[];
    }

    void flushFile() {
      flushHunk();
      if (currentPath != null && currentHunks.isNotEmpty) {
        files.add(DiffFile(
          id: currentPath!,
          path: currentPath!,
          hunks: currentHunks,
        ));
      }
      currentPath = null;
      currentHunks = <DiffHunk>[];
    }

    for (final line in raw.split('\n')) {
      final clean = line.endsWith('\r') ? line.substring(0, line.length - 1) : line;
      if (clean.startsWith('diff --git ')) {
        flushFile();
        final parts = clean.split(' ');
        if (parts.isNotEmpty) {
          final bPart = parts.last;
          currentPath = bPart.startsWith('b/') ? bPart.substring(2) : bPart;
        }
      } else if (clean.startsWith('+++ b/')) {
        currentPath = clean.substring(6);
      } else if (clean.startsWith('@@ ')) {
        flushHunk();
        currentHunkHeader = clean;
        final starts = _parseHunkStarts(clean);
        oldNum = starts.$1;
        newNum = starts.$2;
      } else if (currentHunkHeader != null) {
        lineIndex += 1;
        if (clean.startsWith('+') && !clean.startsWith('+++')) {
          currentLines.add(DiffLine(
            id: 'l-$lineIndex',
            kind: DiffLineKind.added,
            newLine: newNum,
            text: clean.substring(1),
          ));
          newNum += 1;
        } else if (clean.startsWith('-') && !clean.startsWith('---')) {
          currentLines.add(DiffLine(
            id: 'l-$lineIndex',
            kind: DiffLineKind.removed,
            oldLine: oldNum,
            text: clean.substring(1),
          ));
          oldNum += 1;
        } else if (clean.startsWith(' ')) {
          currentLines.add(DiffLine(
            id: 'l-$lineIndex',
            kind: DiffLineKind.context,
            oldLine: oldNum,
            newLine: newNum,
            text: clean.substring(1),
          ));
          oldNum += 1;
          newNum += 1;
        }
      }
    }
    flushFile();
    return files;
  }

  static (int, int) _parseHunkStarts(String header) {
    var oldStart = 1;
    var newStart = 1;
    for (final part in header.split(' ')) {
      if (part.startsWith('-')) {
        final num = part.substring(1).split(',').first;
        oldStart = int.tryParse(num) ?? 1;
      } else if (part.startsWith('+')) {
        final num = part.substring(1).split(',').first;
        newStart = int.tryParse(num) ?? 1;
      }
    }
    return (oldStart, newStart);
  }
}

/// Formats relative time concisely ("just now", "2m ago", "3h ago", "4d ago").
String formatRelativeTime(DateTime date, {DateTime? now}) {
  final diff = (now ?? DateTime.now()).difference(date);
  if (diff.inSeconds < 45) return 'just now';
  if (diff.inMinutes < 60) return '${diff.inMinutes}m ago';
  if (diff.inHours < 24) return '${diff.inHours}h ago';
  return '${diff.inDays}d ago';
}

/// Formats session elapsed duration matching desktop Agents ("11 min", "2 hr").
String? formatElapsedSince(int? epochSeconds, {DateTime? now}) {
  if (epochSeconds == null || epochSeconds <= 0) return null;
  final started = DateTime.fromMillisecondsSinceEpoch(epochSeconds * 1000);
  final diff = (now ?? DateTime.now()).difference(started);
  if (diff.isNegative) return null;
  if (diff.inSeconds < 60) return '< 1 min';
  if (diff.inMinutes < 60) return '${diff.inMinutes} min';
  if (diff.inHours < 24) return '${diff.inHours} hr';
  return '${diff.inDays} d';
}

/// Canonical compound key identifying a session across paired hosts.
String sessionPoolKey(String hostId, String sessionName) =>
    '$hostId::$sessionName';

/// Canonical compound key identifying a session's integrated bottom shell.
String shellPoolKey(String hostId, String sessionName) =>
    'shell::$hostId::$sessionName';
