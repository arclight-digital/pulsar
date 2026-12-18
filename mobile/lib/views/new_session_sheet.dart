import 'package:collection/collection.dart';
import 'package:material_ui/material_ui.dart';
import '../models/pulsar_models.dart';
import '../state/app_state.dart';
import '../theme/pulsar_theme.dart';
import '../theme/session_glyph.dart';

/// Modal bottom sheet used on narrow phone layouts to start a new session.
class NewSessionSheet extends StatefulWidget {
  final AppState appState;
  final HostConfig host;

  const NewSessionSheet({
    super.key,
    required this.appState,
    required this.host,
  });

  @override
  State<NewSessionSheet> createState() => _NewSessionSheetState();
}

class _NewSessionSheetState extends State<NewSessionSheet> {
  static const _agents = ['claude', 'agy', 'codex', 'opencode'];

  String _agent = 'claude';
  final _nameCtrl = TextEditingController();
  late final TextEditingController _dirCtrl;
  bool _worktree = false;
  bool _sandbox = false;
  bool _starting = false;
  String? _error;

  @override
  void initState() {
    super.initState();
    final recent = widget.appState.recentDirectoriesForHost(widget.host.id);
    _dirCtrl = TextEditingController(
      text: recent.isNotEmpty ? recent.first : '~/projects',
    );
  }

  @override
  void dispose() {
    _nameCtrl.dispose();
    _dirCtrl.dispose();
    super.dispose();
  }

  Future<void> _start() async {
    final name = _nameCtrl.text.trim();
    if (name.isEmpty || _starting) return;
    setState(() {
      _starting = true;
      _error = null;
    });
    try {
      await widget.appState.transportFor(widget.host).startSession(
            agent: _agent,
            name: name,
            directory: _dirCtrl.text.trim().isEmpty
                ? '~/projects'
                : _dirCtrl.text.trim(),
            worktree: _worktree,
            sandbox: _sandbox,
          );
      PulsarHaptics.heavy();
      await widget.appState.refresh(silent: true);
      widget.appState.showToast('Started $name');
      if (mounted) Navigator.of(context).pop(name);
    } catch (e) {
      PulsarHaptics.heavy();
      if (mounted) {
        setState(() {
          _error = e.toString();
          _starting = false;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    final cleanName = _nameCtrl.text.trim();
    final recentDirs = widget.appState.recentDirectoriesForHost(widget.host.id);

    return Padding(
      padding: EdgeInsets.only(bottom: MediaQuery.viewInsetsOf(context).bottom),
      child: Container(
        padding: const EdgeInsets.fromLTRB(18, 12, 18, 22),
        decoration: BoxDecoration(
          color: c.elevated,
          borderRadius: const BorderRadius.vertical(top: Radius.circular(24)),
          border: Border(top: BorderSide(color: c.border)),
        ),
        child: SafeArea(
          top: false,
          child: SingleChildScrollView(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Row(
                  children: [
                    TextButton(
                      onPressed: () => Navigator.pop(context),
                      child: const Text('Cancel'),
                    ),
                    Expanded(
                      child: Text(
                        'New session',
                        textAlign: TextAlign.center,
                        style: PulsarFonts.displayStyle(size: 17, color: c.star),
                      ),
                    ),
                    TextButton(
                      onPressed: (cleanName.isEmpty || _starting) ? null : _start,
                      child: _starting
                          ? const SizedBox(
                              width: 16,
                              height: 16,
                              child: CircularProgressIndicator(strokeWidth: 2),
                            )
                          : const Text('Start'),
                    ),
                  ],
                ),
                const SizedBox(height: 10),

                // Live deterministic SessionGlyph preview
                Row(
                  children: [
                    SessionGlyph(
                      seed: cleanName.isEmpty ? _agent : cleanName,
                      state: SessionState.running,
                      size: 46,
                    ),
                    const SizedBox(width: 14),
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            cleanName.isEmpty ? 'New session' : cleanName,
                            style: PulsarFonts.displayStyle(
                              size: 17,
                              color: c.star,
                            ),
                          ),
                          Text(
                            '$_agent on ${widget.host.label}',
                            style: PulsarFonts.monoStyle(
                              size: 12,
                              color: c.peri,
                            ),
                          ),
                        ],
                      ),
                    ),
                  ],
                ),
                const SizedBox(height: 16),

                SegmentedButton<String>(
                  showSelectedIcon: false,
                  segments: [
                    for (final a in _agents)
                      ButtonSegment(value: a, label: Text(a)),
                  ],
                  selected: {_agent},
                  onSelectionChanged: (set) {
                    PulsarHaptics.selection();
                    setState(() => _agent = set.first);
                  },
                ),
                const SizedBox(height: 14),

                TextField(
                  controller: _nameCtrl,
                  autocorrect: false,
                  enableSuggestions: false,
                  onChanged: (_) => setState(() {}),
                  decoration: const InputDecoration(
                    labelText: 'Session name (e.g. fix-auth)',
                    border: OutlineInputBorder(),
                  ),
                ),
                const SizedBox(height: 10),

                TextField(
                  controller: _dirCtrl,
                  autocorrect: false,
                  enableSuggestions: false,
                  style: PulsarFonts.monoStyle(size: 13, color: c.star),
                  onChanged: (_) => setState(() {}),
                  decoration: const InputDecoration(
                    labelText: 'Project folder',
                    border: OutlineInputBorder(),
                  ),
                ),

                if (recentDirs.isNotEmpty) ...[
                  const SizedBox(height: 8),
                  SingleChildScrollView(
                    scrollDirection: Axis.horizontal,
                    child: Row(
                      children: [
                        for (final dir in recentDirs) ...[
                          ChoiceChip(
                            label: Text(
                              dir
                                      .split('/')
                                      .where((p) => p.isNotEmpty)
                                      .lastOrNull ??
                                  dir,
                              style: PulsarFonts.monoStyle(size: 11),
                            ),
                            selected: _dirCtrl.text == dir,
                            onSelected: (_) {
                              PulsarHaptics.selection();
                              setState(() => _dirCtrl.text = dir);
                            },
                          ),
                          const SizedBox(width: 6),
                        ],
                      ],
                    ),
                  ),
                ],
                const SizedBox(height: 8),

                SwitchListTile.adaptive(
                  contentPadding: EdgeInsets.zero,
                  title: const Text('Git worktree'),
                  value: _worktree,
                  onChanged: (v) => setState(() => _worktree = v),
                ),
                SwitchListTile.adaptive(
                  contentPadding: EdgeInsets.zero,
                  title: const Text('Sandboxed'),
                  value: _sandbox,
                  onChanged: (v) => setState(() => _sandbox = v),
                ),

                if (_error != null) ...[
                  const SizedBox(height: 6),
                  Text(_error!, style: TextStyle(fontSize: 12, color: c.red)),
                ],
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// Inline desktop-parity launcher card shown inside the tablet main stage when
/// starting a new session (`+` button or `Cmd/Ctrl+N`).
class NewSessionLauncher extends StatefulWidget {
  final AppState appState;
  final HostConfig initialHost;
  final ValueChanged<SessionDestination> onCreated;
  final VoidCallback? onCancel;

  const NewSessionLauncher({
    super.key,
    required this.appState,
    required this.initialHost,
    required this.onCreated,
    this.onCancel,
  });

  @override
  State<NewSessionLauncher> createState() => _NewSessionLauncherState();
}

class _NewSessionLauncherState extends State<NewSessionLauncher> {
  static const _agents = ['claude', 'agy', 'codex', 'opencode'];

  late String _hostId;
  String _agent = 'claude';
  final _nameCtrl = TextEditingController();
  late final TextEditingController _dirCtrl;
  bool _worktree = false;
  bool _sandbox = false;
  bool _starting = false;
  String? _error;

  HostConfig get _selectedHost =>
      widget.appState.hostById(_hostId) ?? widget.initialHost;

  @override
  void initState() {
    super.initState();
    _hostId = widget.initialHost.id;
    final recent = widget.appState.recentDirectoriesForHost(_hostId);
    _dirCtrl = TextEditingController(
      text: recent.isNotEmpty ? recent.first : '~/projects',
    );
  }

  @override
  void didUpdateWidget(covariant NewSessionLauncher oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.appState.hostById(_hostId) == null) {
      _hostId = widget.initialHost.id;
    }
  }

  @override
  void dispose() {
    _nameCtrl.dispose();
    _dirCtrl.dispose();
    super.dispose();
  }

  void _selectHost(HostConfig host) {
    if (host.id == _hostId) return;
    PulsarHaptics.selection();
    final recent = widget.appState.recentDirectoriesForHost(host.id);
    setState(() {
      _hostId = host.id;
      if (recent.isNotEmpty) {
        _dirCtrl.text = recent.first;
      }
    });
  }

  Future<void> _start() async {
    final name = _nameCtrl.text.trim();
    if (name.isEmpty || _starting) return;
    final host = _selectedHost;
    setState(() {
      _starting = true;
      _error = null;
    });
    try {
      await widget.appState.transportFor(host).startSession(
            agent: _agent,
            name: name,
            directory: _dirCtrl.text.trim().isEmpty
                ? '~/projects'
                : _dirCtrl.text.trim(),
            worktree: _worktree,
            sandbox: _sandbox,
          );
      PulsarHaptics.heavy();
      await widget.appState.refresh(silent: true);
      widget.appState.showToast('Started $name');
      if (mounted) {
        widget.onCreated(SessionDestination(name, hostId: host.id));
      }
    } catch (e) {
      PulsarHaptics.heavy();
      if (mounted) {
        setState(() {
          _error = e.toString();
          _starting = false;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    final host = _selectedHost;
    final cleanName = _nameCtrl.text.trim();
    final recentDirs = widget.appState.recentDirectoriesForHost(host.id);
    final hosts = widget.appState.hosts;

    return Center(
      child: SingleChildScrollView(
        padding: const EdgeInsets.all(24),
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 520),
          child: Material(
            key: const ValueKey('pulsar-inline-launcher'),
            color: c.card,
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(20),
              side: BorderSide(color: c.border),
            ),
            clipBehavior: Clip.antiAlias,
            child: Padding(
              padding: const EdgeInsets.all(22),
              child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                // Header
                Row(
                  children: [
                    SessionGlyph(
                      seed: cleanName.isEmpty ? _agent : cleanName,
                      state: SessionState.running,
                      size: 46,
                    ),
                    const SizedBox(width: 14),
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            cleanName.isEmpty ? 'New session' : cleanName,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: PulsarFonts.displayStyle(
                              size: 19,
                              color: c.star,
                            ),
                          ),
                          const SizedBox(height: 2),
                          Text(
                            '$_agent on ${host.label}',
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: PulsarFonts.monoStyle(
                              size: 12,
                              color: c.peri,
                            ),
                          ),
                        ],
                      ),
                    ),
                    if (widget.onCancel != null)
                      IconButton(
                        tooltip: 'Close launcher',
                        onPressed: widget.onCancel,
                        icon: Icon(Icons.close, size: 19, color: c.dim),
                      ),
                  ],
                ),

                if (hosts.length > 1) ...[
                  const SizedBox(height: 16),
                  Text(
                    'Machine',
                    style: TextStyle(
                      fontSize: 12,
                      fontWeight: FontWeight.w600,
                      color: c.dim,
                    ),
                  ),
                  const SizedBox(height: 6),
                  Wrap(
                    spacing: 6,
                    runSpacing: 6,
                    children: [
                      for (final h in hosts)
                        ChoiceChip(
                          label: Text(h.label),
                          selected: h.id == host.id,
                          onSelected: (_) => _selectHost(h),
                        ),
                    ],
                  ),
                ],

                const SizedBox(height: 16),
                SegmentedButton<String>(
                  showSelectedIcon: false,
                  segments: [
                    for (final a in _agents)
                      ButtonSegment(value: a, label: Text(a)),
                  ],
                  selected: {_agent},
                  onSelectionChanged: (set) {
                    PulsarHaptics.selection();
                    setState(() => _agent = set.first);
                  },
                ),

                const SizedBox(height: 16),
                TextField(
                  key: const ValueKey('launcher-session-name'),
                  controller: _nameCtrl,
                  autocorrect: false,
                  enableSuggestions: false,
                  textInputAction: TextInputAction.next,
                  onChanged: (_) => setState(() {}),
                  onSubmitted: (_) => _start(),
                  decoration: const InputDecoration(
                    labelText: 'Session name (e.g. fix-auth)',
                    border: OutlineInputBorder(),
                  ),
                ),

                const SizedBox(height: 12),
                TextField(
                  key: const ValueKey('launcher-project-dir'),
                  controller: _dirCtrl,
                  autocorrect: false,
                  enableSuggestions: false,
                  style: PulsarFonts.monoStyle(size: 13, color: c.star),
                  onChanged: (_) => setState(() {}),
                  onSubmitted: (_) => _start(),
                  decoration: const InputDecoration(
                    labelText: 'Project folder',
                    border: OutlineInputBorder(),
                  ),
                ),

                if (recentDirs.isNotEmpty) ...[
                  const SizedBox(height: 8),
                  Wrap(
                    spacing: 6,
                    runSpacing: 6,
                    children: [
                      for (final dir in recentDirs)
                        ChoiceChip(
                          label: Text(
                            dir
                                    .split('/')
                                    .where((p) => p.isNotEmpty)
                                    .lastOrNull ??
                                dir,
                            style: PulsarFonts.monoStyle(size: 11),
                          ),
                          selected: _dirCtrl.text == dir,
                          onSelected: (_) {
                            PulsarHaptics.selection();
                            setState(() => _dirCtrl.text = dir);
                          },
                        ),
                    ],
                  ),
                ],

                const SizedBox(height: 12),
                SwitchListTile.adaptive(
                  contentPadding: EdgeInsets.zero,
                  title: const Text('Git worktree'),
                  subtitle: Text(
                    'Creates an isolated branch and worktree folder.',
                    style: TextStyle(fontSize: 12, color: c.dim),
                  ),
                  value: _worktree,
                  onChanged: (v) => setState(() => _worktree = v),
                ),
                SwitchListTile.adaptive(
                  contentPadding: EdgeInsets.zero,
                  title: const Text('Sandboxed'),
                  subtitle: Text(
                    'Limits the session to this project folder.',
                    style: TextStyle(fontSize: 12, color: c.dim),
                  ),
                  value: _sandbox,
                  onChanged: (v) => setState(() => _sandbox = v),
                ),

                if (_error != null) ...[
                  const SizedBox(height: 8),
                  Text(_error!, style: TextStyle(fontSize: 12, color: c.red)),
                ],

                const SizedBox(height: 16),
                FilledButton.icon(
                  key: const ValueKey('launcher-start-button'),
                  onPressed: (cleanName.isEmpty || _starting) ? null : _start,
                  icon: _starting
                      ? const SizedBox(
                          width: 16,
                          height: 16,
                          child: CircularProgressIndicator(strokeWidth: 2),
                        )
                      : const Icon(Icons.play_arrow_rounded, size: 19),
                  label: Text(_starting ? 'Starting...' : 'Start session'),
                  style: FilledButton.styleFrom(
                    padding: const EdgeInsets.symmetric(vertical: 14),
                  ),
                ),
              ],
            ),
          ),
          ),
        ),
      ),
    );
  }
}
