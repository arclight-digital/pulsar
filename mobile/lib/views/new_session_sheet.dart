import 'package:collection/collection.dart';
import 'package:flutter/material.dart';
import '../models/pulsar_models.dart';
import '../state/app_state.dart';
import '../theme/pulsar_theme.dart';
import '../theme/session_glyph.dart';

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
    final recent = widget.appState.recentDirectories;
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
            directory: _dirCtrl.text.trim().isEmpty ? '~/projects' : _dirCtrl.text.trim(),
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
    final recentDirs = widget.appState.recentDirectories;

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
                            style: PulsarFonts.displayStyle(size: 17, color: c.star),
                          ),
                          Text(
                            '$_agent on ${widget.host.label}',
                            style: PulsarFonts.monoStyle(size: 12, color: c.peri),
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
                    labelText: 'Project directory',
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
                              dir.split('/').where((p) => p.isNotEmpty).lastOrNull ?? dir,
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
                  title: const Text('Own git worktree'),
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
