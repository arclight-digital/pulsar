import 'package:collection/collection.dart';
import 'package:flutter/material.dart';
import '../models/pulsar_models.dart';
import '../state/app_state.dart';
import '../theme/pulsar_theme.dart';
import '../theme/session_glyph.dart';
import 'diff_view.dart';
import 'inbox_view.dart';
import 'terminal_view.dart';

class SessionDetailScreen extends StatefulWidget {
  final AppState appState;
  final HostConfig host;
  final String sessionName;
  final bool embedded;

  const SessionDetailScreen({
    super.key,
    required this.appState,
    required this.host,
    required this.sessionName,
    this.embedded = false,
  });

  @override
  State<SessionDetailScreen> createState() => _SessionDetailScreenState();
}

class _SessionDetailScreenState extends State<SessionDetailScreen> {
  int _tab = 0; // 0 = Terminal, 1 = Changes, 2 = Inbox
  int _reconnectNonce = 0;
  bool _resumedEnded = false;

  @override
  void initState() {
    super.initState();
    if (widget.appState.hasPendingPaste(widget.sessionName)) {
      _resumedEnded = true;
    }
  }

  PulsarSession? get _session =>
      widget.appState.sessions
          .where((s) => s.name == widget.sessionName)
          .firstOrNull ??
      widget.appState.archivedSessions
          .where((s) => s.name == widget.sessionName)
          .firstOrNull;

  Future<void> _promptRename(PulsarSession session) async {
    final controller = TextEditingController(text: session.title ?? session.name);
    final result = await showDialog<String>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('Rename session'),
        content: TextField(
          controller: controller,
          autofocus: true,
          decoration: const InputDecoration(labelText: 'Title'),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(ctx),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(ctx, controller.text.trim()),
            child: const Text('Save'),
          ),
        ],
      ),
    );
    controller.dispose();
    if (result != null) {
      await widget.appState.renameSession(session, result);
    }
  }

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    return ListenableBuilder(
      listenable: widget.appState,
      builder: (context, _) {
        final session = _session;
        if (session == null) {
          return Scaffold(
            backgroundColor: Colors.transparent,
            appBar: AppBar(automaticallyImplyLeading: !widget.embedded),
            body: Center(
              child: Text(
                'Session ended or removed.',
                style: TextStyle(color: c.muted),
              ),
            ),
          );
        }

        final unreadCount = widget.appState.messages
            .where((m) => m.to == session.name && m.isWaiting)
            .length;

        final subtitleParts = <String>[
          if (session.agent != null) session.agent!,
          session.statusPhrase,
          if (session.usage?.formattedContext != null)
            session.usage!.formattedContext!,
        ];

        final content = Column(
          children: [
            _buildTabBar(context, session: session, unreadCount: unreadCount),
            Expanded(
              child: switch (_tab) {
                0 => (session.state == SessionState.ended && !_resumedEnded)
                    ? _StoppedSessionCard(
                        session: session,
                        waitingMessages: unreadCount,
                        onContinue: () {
                          PulsarHaptics.tap();
                          setState(() => _resumedEnded = true);
                        },
                        onArchive: () async {
                          await widget.appState.archiveSession(session);
                          if (!widget.embedded && context.mounted) {
                            Navigator.of(context).pop();
                          }
                        },
                      )
                    : PulsarTerminalPane(
                        key: ValueKey('term-${session.name}-$_reconnectNonce'),
                        appState: widget.appState,
                        transport: widget.appState.transportFor(widget.host),
                        sessionName: session.name,
                      ),
                1 => DiffView(
                    appState: widget.appState,
                    host: widget.host,
                    session: session,
                    onPasteIntoTerminal: (text) {
                      widget.appState.queueTerminalPaste(session.name, text);
                      setState(() {
                        _resumedEnded = true;
                        _tab = 0;
                      });
                    },
                  ),
                _ => InboxView(
                    appState: widget.appState,
                    host: widget.host,
                    session: session,
                    onJumpToTerminal: () {
                      setState(() {
                        _resumedEnded = true;
                        _tab = 0;
                      });
                    },
                  ),
              },
            ),
          ],
        );

        return Scaffold(
          backgroundColor: Colors.transparent,
          appBar: AppBar(
            automaticallyImplyLeading: !widget.embedded,
            titleSpacing: widget.embedded ? 16 : 0,
            title: Row(
              children: [
                SessionGlyph(
                  seed: session.iconSeed,
                  state: session.state,
                  size: 28,
                ),
                const SizedBox(width: 9),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        session.displayTitle,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: PulsarFonts.displayStyle(size: 15, color: c.star),
                      ),
                      Row(
                        children: [
                          Flexible(
                            child: Text(
                              subtitleParts.join(' · '),
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                        style: PulsarFonts.monoStyle(
                          size: 11,
                          weight: FontWeight.w500,
                          color: session.state == SessionState.waiting
                              ? c.accent
                              : c.dim,
                        ),
                            ),
                          ),
                          if (session.usage?.contextPercent != null) ...[
                            const SizedBox(width: 6),
                            ContextMeterBar(
                              percent: session.usage!.contextPercent!,
                              width: 26,
                            ),
                          ],
                        ],
                      ),
                    ],
                  ),
                ),
              ],
            ),
            actions: [
              PopupMenuButton<String>(
                icon: const Icon(Icons.more_horiz),
                onSelected: (choice) async {
                  switch (choice) {
                    case 'reconnect':
                      PulsarHaptics.tap();
                      setState(() => _reconnectNonce++);
                    case 'rename':
                      await _promptRename(session);
                    case 'stop':
                      await widget.appState.stopSession(session);
                    case 'archive':
                      await widget.appState.archiveSession(session);
                      if (!widget.embedded && context.mounted) {
                        Navigator.of(context).pop();
                      }
                    case 'unarchive':
                      await widget.appState.unarchiveSession(session);
                  }
                },
                itemBuilder: (ctx) => [
                  if (_tab == 0 && (session.state != SessionState.ended || _resumedEnded))
                    const PopupMenuItem(
                      value: 'reconnect',
                      child: ListTile(
                        dense: true,
                        leading: Icon(Icons.refresh),
                        title: Text('Reconnect terminal'),
                      ),
                    ),
                  const PopupMenuItem(
                    value: 'rename',
                    child: ListTile(
                      dense: true,
                      leading: Icon(Icons.edit_outlined),
                      title: Text('Rename session'),
                    ),
                  ),
                  if (session.state != SessionState.ended)
                    PopupMenuItem(
                      value: 'stop',
                      child: ListTile(
                        dense: true,
                        leading: Icon(Icons.stop_circle_outlined, color: c.red),
                        title: Text('Stop session', style: TextStyle(color: c.red)),
                      ),
                    ),
                  const PopupMenuDivider(),
                  if (session.isArchived)
                    const PopupMenuItem(
                      value: 'unarchive',
                      child: ListTile(
                        dense: true,
                        leading: Icon(Icons.unarchive_outlined),
                        title: Text('Unarchive'),
                      ),
                    )
                  else
                    const PopupMenuItem(
                      value: 'archive',
                      child: ListTile(
                        dense: true,
                        leading: Icon(Icons.archive_outlined),
                        title: Text('Archive session'),
                      ),
                    ),
                ],
              ),
            ],
          ),
          body: widget.embedded ? content : PulsarBackdrop(child: content),
        );
      },
    );
  }

  Widget _buildTabBar(
    BuildContext context, {
    required PulsarSession session,
    required int unreadCount,
  }) {
    final c = PulsarColors.of(context);
    final items = [
      ('Terminal', null),
      ('Changes', session.snapshots > 0 ? '${session.snapshots}' : null),
      ('Inbox', unreadCount > 0 ? '$unreadCount' : null),
    ];

    return Padding(
      padding: const EdgeInsets.fromLTRB(12, 4, 12, 8),
      child: Container(
        padding: const EdgeInsets.all(4),
        decoration: BoxDecoration(
          color: c.card,
          borderRadius: BorderRadius.circular(16),
          border: Border.all(color: c.border),
        ),
        child: Row(
          children: [
            for (var i = 0; i < items.length; i++)
              Expanded(
                child: Semantics(
                  button: true,
                  selected: _tab == i,
                  label: items[i].$1,
                  child: Material(
                    color: Colors.transparent,
                    child: InkWell(
                      borderRadius: BorderRadius.circular(12),
                      onTap: () {
                        PulsarHaptics.selection();
                        setState(() => _tab = i);
                      },
                      child: AnimatedContainer(
                        duration: const Duration(milliseconds: 160),
                        constraints: const BoxConstraints(minHeight: 40),
                        padding: const EdgeInsets.symmetric(vertical: 8),
                        decoration: BoxDecoration(
                          color: _tab == i ? c.accentSoft : Colors.transparent,
                          borderRadius: BorderRadius.circular(12),
                          border: Border.all(
                            color: _tab == i
                                ? c.accent.withValues(alpha: 0.65)
                                : Colors.transparent,
                          ),
                        ),
                        child: Row(
                          mainAxisAlignment: MainAxisAlignment.center,
                          children: [
                            Text(
                              items[i].$1,
                              style: TextStyle(
                                fontSize: 13,
                                fontWeight: _tab == i ? FontWeight.w700 : FontWeight.w500,
                                color: _tab == i ? c.accent : c.dim,
                              ),
                            ),
                            if (items[i].$2 != null) ...[
                              const SizedBox(width: 5),
                              Container(
                                padding: const EdgeInsets.symmetric(
                                  horizontal: 6,
                                  vertical: 1,
                                ),
                                decoration: BoxDecoration(
                                  color: i == 2 ? c.accentSoft : c.deep,
                                  borderRadius: BorderRadius.circular(999),
                                ),
                                child: Text(
                                  items[i].$2!,
                                  style: PulsarFonts.monoStyle(
                                    size: 10,
                                    weight: FontWeight.w700,
                                    color: i == 2 ? c.accent : c.dim,
                                  ),
                                ),
                              ),
                            ],
                          ],
                        ),
                      ),
                    ),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
  }
}

class _StoppedSessionCard extends StatelessWidget {
  final PulsarSession session;
  final int waitingMessages;
  final VoidCallback onContinue;
  final VoidCallback onArchive;

  const _StoppedSessionCard({
    required this.session,
    required this.waitingMessages,
    required this.onContinue,
    required this.onArchive,
  });

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    return ListView(
      padding: const EdgeInsets.fromLTRB(24, 24, 24, 32),
      children: [
        Center(
          child: SessionGlyph(
            seed: session.iconSeed,
            state: SessionState.ended,
            size: 64,
          ),
        ),
        const SizedBox(height: 16),
        Text(
          session.displayTitle,
          textAlign: TextAlign.center,
          style: PulsarFonts.displayStyle(size: 22, color: c.star),
        ),
        const SizedBox(height: 6),
        Text(
          session.lastActiveDate != null
              ? 'Stopped ${formatRelativeTime(session.lastActiveDate!)}'
              : 'Session stopped',
          textAlign: TextAlign.center,
          style: TextStyle(fontSize: 14, color: c.dim),
        ),
        const SizedBox(height: 20),
        Container(
          padding: const EdgeInsets.all(16),
          decoration: BoxDecoration(
            color: c.card,
            borderRadius: BorderRadius.circular(20),
            border: Border.all(color: c.border),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              if (session.agent != null)
                _metaRow(c, 'Agent', session.agent!, mono: true),
              if (session.dir != null)
                _metaRow(c, 'Folder', session.dir!, mono: true),
              _metaRow(
                c,
                'Snapshots',
                session.snapshots == 1 ? '1 saved' : '${session.snapshots} saved',
              ),
              if (waitingMessages > 0)
                _metaRow(
                  c,
                  'Waiting',
                  waitingMessages == 1
                      ? '1 message in Inbox'
                      : '$waitingMessages messages in Inbox',
                ),
            ],
          ),
        ),
        const SizedBox(height: 20),
        FilledButton.icon(
          onPressed: onContinue,
          icon: const Icon(Icons.play_arrow_rounded),
          label: const Text('Continue session'),
          style: FilledButton.styleFrom(
            padding: const EdgeInsets.symmetric(vertical: 14),
          ),
        ),
        if (!session.isArchived) ...[
          const SizedBox(height: 10),
          OutlinedButton.icon(
            onPressed: onArchive,
            icon: const Icon(Icons.archive_outlined),
            label: const Text('Archive'),
            style: OutlinedButton.styleFrom(
              padding: const EdgeInsets.symmetric(vertical: 12),
            ),
          ),
        ],
      ],
    );
  }

  Widget _metaRow(PulsarColors c, String label, String value, {bool mono = false}) {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 4),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.baseline,
        textBaseline: TextBaseline.alphabetic,
        children: [
          SizedBox(
            width: 82,
            child: Text(
              label,
              style: TextStyle(
                fontSize: 12,
                fontWeight: FontWeight.w600,
                color: c.dim,
              ),
            ),
          ),
          Expanded(
            child: SelectableText(
              value,
              style: mono
                  ? PulsarFonts.monoStyle(size: 12, color: c.star)
                  : TextStyle(fontSize: 13, color: c.star),
            ),
          ),
        ],
      ),
    );
  }
}
