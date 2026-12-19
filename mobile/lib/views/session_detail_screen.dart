import 'package:material_ui/material_ui.dart';
import '../models/pulsar_models.dart';
import '../state/app_state.dart';
import '../theme/pulsar_theme.dart';
import '../theme/session_glyph.dart';
import 'changes_rail.dart';
import 'diff_view.dart';
import 'inbox_view.dart';
import 'shell_split_panel.dart';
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
  static const _dockedRailBreakpoint = 1024.0;

  int _tab = 0; // Phone-only: 0 = Terminal, 1 = Changes, 2 = Inbox
  int _reconnectNonce = 0;
  bool _resumedEnded = false;
  bool? _wasDocked;

  @override
  void initState() {
    super.initState();
    if (widget.appState.hasPendingPaste(
      widget.sessionName,
      hostId: widget.host.id,
    )) {
      _resumedEnded = true;
    }
  }

  @override
  void didUpdateWidget(covariant SessionDetailScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.sessionName != widget.sessionName ||
        oldWidget.host.id != widget.host.id) {
      _resumedEnded = widget.appState.hasPendingPaste(
        widget.sessionName,
        hostId: widget.host.id,
      );
    }
  }

  PulsarSession? get _session =>
      widget.appState.findSession(widget.sessionName, hostId: widget.host.id);

  Future<void> _promptRename(PulsarSession session) async {
    final controller =
        TextEditingController(text: session.title ?? session.name);
    final result = await showDialog<String>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('Rename session'),
        content: TextField(
          controller: controller,
          autofocus: true,
          decoration: InputDecoration(
            labelText: 'Title',
            helperText: 'Shown in the sidebar for ${session.name}.',
          ),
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
          final missing = Scaffold(
            backgroundColor: Colors.transparent,
            appBar: AppBar(automaticallyImplyLeading: !widget.embedded),
            body: Center(
              child: Text(
                'Session not found.',
                style: TextStyle(color: c.muted),
              ),
            ),
          );
          return widget.embedded ? missing : PulsarBackdrop(child: missing);
        }

        final unreadCount = widget.appState.messages
            .where((m) =>
                m.to == session.name &&
                m.isWaiting &&
                (m.hostId == null || m.hostId == widget.host.id))
            .length;

        if (widget.embedded) {
          return _buildTabletStage(
            context,
            session: session,
            unreadCount: unreadCount,
          );
        }
        return _buildPhoneScreen(
          context,
          session: session,
          unreadCount: unreadCount,
        );
      },
    );
  }

  // MARK: - Tablet 3-Pane Desktop Stage

  Widget _buildTabletStage(
    BuildContext context, {
    required PulsarSession session,
    required int unreadCount,
  }) {
    final c = PulsarColors.of(context);
    final windowWidth = MediaQuery.sizeOf(context).width;
    final dockedRail = windowWidth >= _dockedRailBreakpoint;

    // Match desktop Pulsar Agents: shrinking below the docked breakpoint closes
    // an open rail; widening back never auto-opens a closed rail.
    if (_wasDocked == true && !dockedRail && widget.appState.railOpen) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) widget.appState.setRailOpen(false);
      });
    }
    _wasDocked = dockedRail;

    final isLive = session.state != SessionState.ended || _resumedEnded;
    final shellOpen =
        isLive && widget.appState.isShellOpen(widget.host.id, session.name);
    final railOpen = widget.appState.railOpen;
    final railTab = widget.appState.railTab;

    final pooled = isLive
        ? widget.appState.terminalPool.acquireAgent(
            host: widget.host,
            sessionName: session.name,
            transport: widget.appState.transportFor(widget.host),
          )
        : null;

    final centerStage = LayoutBuilder(
      builder: (context, constraints) {
        final maxShellHeight =
            (constraints.maxHeight * 0.45).clamp(140.0, 420.0);
        final shellHeight =
            widget.appState.shellHeight.clamp(140.0, maxShellHeight);

        return Column(
          children: [
            Expanded(
              child: pooled == null
                  ? Center(
                      child: ConstrainedBox(
                        constraints: const BoxConstraints(maxWidth: 460),
                        child: _StoppedSessionCard(
                          session: session,
                          waitingMessages: unreadCount,
                          onContinue: () {
                            PulsarHaptics.tap();
                            setState(() => _resumedEnded = true);
                          },
                          onArchive: () async {
                            await widget.appState.archiveSession(session);
                          },
                        ),
                      ),
                    )
                  : PulsarTerminalPane(
                      key: ValueKey('pooled-term-${widget.host.id}-${session.name}'),
                      appState: widget.appState,
                      host: widget.host,
                      session: session,
                      transport: widget.appState.transportFor(widget.host),
                      externalBridge: pooled.bridge,
                      viewTag: pooled.viewTag,
                      onReconnectExternal: () {
                        widget.appState.terminalPool.reconnectAgent(
                          host: widget.host,
                          sessionName: session.name,
                          transport: widget.appState.transportFor(widget.host),
                        );
                      },
                      unreadMessages: unreadCount,
                      tabletMode: true,
                      shellOpen: shellOpen,
                      railOpen: railOpen,
                      railTab: railTab,
                      onToggleShell: () => widget.appState
                          .toggleShell(widget.host.id, session.name),
                      onOpenChanges: () => widget.appState.toggleRail(tab: 0),
                      onOpenInbox: () => widget.appState.toggleRail(tab: 1),
                    ),
            ),
            if (shellOpen)
              ShellSplitPanel(
                key: ValueKey('shell-${widget.host.id}-${session.name}'),
                appState: widget.appState,
                host: widget.host,
                session: session,
                height: shellHeight,
                onResize: (h) => widget.appState.setShellHeight(h),
                onClose: () => widget.appState
                    .setShellOpen(widget.host.id, session.name, false),
              ),
          ],
        );
      },
    );

    Widget buildRail() {
      return ChangesRail(
        appState: widget.appState,
        host: widget.host,
        session: session,
        unreadMessages: unreadCount,
        activeTab: railTab,
        onSelectTab: (t) => widget.appState.setRailTab(t),
        onClose: () => widget.appState.setRailOpen(false),
        onPasteIntoTerminal: (text) {
          widget.appState.queueTerminalPaste(
            session.name,
            text,
            hostId: widget.host.id,
          );
          if (session.state == SessionState.ended && !_resumedEnded) {
            setState(() => _resumedEnded = true);
          }
          if (!dockedRail) {
            widget.appState.setRailOpen(false);
          }
        },
      );
    }

    return Scaffold(
      backgroundColor: Colors.transparent,
      body: Column(
        children: [
          _buildTabletHeader(
            context,
            session: session,
            unreadCount: unreadCount,
            isLive: isLive,
            shellOpen: shellOpen,
            railOpen: railOpen,
          ),
          Expanded(
            child: LayoutBuilder(
              builder: (context, constraints) {
                if (dockedRail) {
                  final maxRail =
                      (constraints.maxWidth - 360).clamp(300.0, 560.0);
                  final railWidth =
                      widget.appState.railWidth.clamp(300.0, maxRail);
                  return Row(
                    children: [
                      Expanded(child: centerStage),
                      if (railOpen) ...[
                        _RailResizeHandle(
                          color: c.border,
                          onDragDelta: (dx) {
                            widget.appState
                                .setRailWidth(railWidth - dx);
                          },
                        ),
                        SizedBox(
                          key: const ValueKey('pulsar-changes-rail-docked'),
                          width: railWidth,
                          child: buildRail(),
                        ),
                      ],
                    ],
                  );
                }

                // Portrait tablet (760-1023dp): slide-over Changes/Inbox rail
                final overlayWidth =
                    (constraints.maxWidth * 0.85).clamp(300.0, 420.0);
                return Stack(
                  children: [
                    Positioned.fill(child: centerStage),
                    if (railOpen) ...[
                      Positioned.fill(
                        child: GestureDetector(
                          key: const ValueKey('pulsar-changes-rail-scrim'),
                          behavior: HitTestBehavior.opaque,
                          onTap: () => widget.appState.setRailOpen(false),
                          child: ColoredBox(
                            color: Colors.black.withValues(alpha: 0.36),
                          ),
                        ),
                      ),
                      Align(
                        alignment: Alignment.centerRight,
                        child: Material(
                          key: const ValueKey('pulsar-changes-rail-overlay'),
                          elevation: 12,
                          color: c.surface,
                          child: SizedBox(
                            width: overlayWidth,
                            height: double.infinity,
                            child: buildRail(),
                          ),
                        ),
                      ),
                    ],
                  ],
                );
              },
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildTabletHeader(
    BuildContext context, {
    required PulsarSession session,
    required int unreadCount,
    required bool isLive,
    required bool shellOpen,
    required bool railOpen,
  }) {
    final c = PulsarColors.of(context);
    final subtitleParts = <String>[
      widget.host.label,
      if (session.dir != null && session.dir!.isNotEmpty)
        session.dir!
      else if (session.projectName != 'Other')
        session.projectName,
    ];
    final hasRailAttention = session.snapshots > 0 || unreadCount > 0;

    return Container(
      constraints: const BoxConstraints(minHeight: 50),
      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 6),
      decoration: BoxDecoration(
        color: c.surface,
        border: Border(bottom: BorderSide(color: c.border, width: 1)),
      ),
      child: Row(
        children: [
          SessionGlyph(
            seed: session.iconSeed,
            state: session.state,
            size: 28,
          ),
          const SizedBox(width: 10),
          Expanded(
            child: Column(
              mainAxisAlignment: MainAxisAlignment.center,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  session.displayTitle,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: PulsarFonts.displayStyle(size: 14.5, color: c.star),
                ),
                Text(
                  subtitleParts.join(' · '),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: PulsarFonts.monoStyle(
                    size: 11,
                    weight: FontWeight.w500,
                    color: c.dim,
                  ),
                ),
              ],
            ),
          ),
          const SizedBox(width: 8),
          if (isLive) ...[
            _HeaderToggleButton(
              key: const ValueKey('header-shell-toggle'),
              icon: Icons.terminal,
              tooltip: shellOpen ? 'Hide shell (Ctrl+`)' : 'Open shell (Ctrl+`)',
              active: shellOpen,
              onTap: () {
                PulsarHaptics.selection();
                widget.appState.toggleShell(widget.host.id, session.name);
              },
            ),
            const SizedBox(width: 6),
          ],
          _HeaderToggleButton(
            key: const ValueKey('header-rail-toggle'),
            icon: Icons.vertical_split_outlined,
            tooltip: railOpen
                ? 'Hide Changes rail (Ctrl+Shift+D)'
                : 'Show Changes rail (Ctrl+Shift+D)',
            active: railOpen,
            showDot: hasRailAttention && !railOpen,
            dotColor: unreadCount > 0 ? c.accent : c.peri,
            onTap: () {
              PulsarHaptics.selection();
              widget.appState.toggleRail();
            },
          ),
          const SizedBox(width: 2),
          _buildSessionMenu(
            context,
            session: session,
            isLive: isLive,
            tabletMode: true,
          ),
        ],
      ),
    );
  }

  // MARK: - Phone Tabbed Screen (Unchanged Behavior)

  Widget _buildPhoneScreen(
    BuildContext context, {
    required PulsarSession session,
    required int unreadCount,
  }) {
    final c = PulsarColors.of(context);
    final subtitleParts = <String>[
      widget.host.label,
      if (session.projectName != 'Other') session.projectName,
    ];
    final isLive = session.state != SessionState.ended || _resumedEnded;

    final content = Column(
      children: [
        _buildTabBar(context, session: session, unreadCount: unreadCount),
        Expanded(
          child: switch (_tab) {
            0 => !isLive
                ? _StoppedSessionCard(
                    session: session,
                    waitingMessages: unreadCount,
                    onContinue: () {
                      PulsarHaptics.tap();
                      setState(() => _resumedEnded = true);
                    },
                    onArchive: () async {
                      await widget.appState.archiveSession(session);
                      if (context.mounted) {
                        Navigator.of(context).pop();
                      }
                    },
                  )
                : PulsarTerminalPane(
                    key: ValueKey('term-${session.name}-$_reconnectNonce'),
                    appState: widget.appState,
                    host: widget.host,
                    session: session,
                    transport: widget.appState.transportFor(widget.host),
                    unreadMessages: unreadCount,
                    onOpenChanges: () => setState(() => _tab = 1),
                    onOpenInbox: () => setState(() => _tab = 2),
                  ),
            1 => DiffView(
                appState: widget.appState,
                host: widget.host,
                session: session,
                onPasteIntoTerminal: (text) {
                  widget.appState.queueTerminalPaste(
                    session.name,
                    text,
                    hostId: widget.host.id,
                  );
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

    return PulsarBackdrop(
      child: Scaffold(
        backgroundColor: Colors.transparent,
        appBar: AppBar(
          automaticallyImplyLeading: true,
          titleSpacing: 0,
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
                    Text(
                      subtitleParts.join(' · '),
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: PulsarFonts.monoStyle(
                        size: 11,
                        weight: FontWeight.w500,
                        color: c.dim,
                      ),
                    ),
                  ],
                ),
              ),
            ],
          ),
          actions: [
            _buildSessionMenu(
              context,
              session: session,
              isLive: isLive,
              tabletMode: false,
            ),
          ],
        ),
        body: content,
      ),
    );
  }

  Widget _buildSessionMenu(
    BuildContext context, {
    required PulsarSession session,
    required bool isLive,
    required bool tabletMode,
  }) {
    final c = PulsarColors.of(context);
    return PopupMenuButton<String>(
      icon: Icon(
        tabletMode ? Icons.more_vert : Icons.more_horiz,
        color: tabletMode ? c.dim : null,
      ),
      onSelected: (choice) async {
        switch (choice) {
          case 'reconnect':
            PulsarHaptics.tap();
            if (tabletMode) {
              widget.appState.terminalPool.reconnectAgent(
                host: widget.host,
                sessionName: session.name,
                transport: widget.appState.transportFor(widget.host),
              );
            } else {
              setState(() => _reconnectNonce++);
            }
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
        if ((tabletMode || _tab == 0) && isLive)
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
              title: Text('Restore'),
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
                                fontWeight: _tab == i
                                    ? FontWeight.w700
                                    : FontWeight.w500,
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

class _HeaderToggleButton extends StatelessWidget {
  final IconData icon;
  final String tooltip;
  final bool active;
  final bool showDot;
  final Color? dotColor;
  final VoidCallback onTap;

  const _HeaderToggleButton({
    super.key,
    required this.icon,
    required this.tooltip,
    required this.active,
    this.showDot = false,
    this.dotColor,
    required this.onTap,
  });

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    return Semantics(
      button: true,
      selected: active,
      label: tooltip,
      child: Tooltip(
        message: tooltip,
        child: Material(
          color: Colors.transparent,
          child: InkWell(
            borderRadius: BorderRadius.circular(10),
            onTap: onTap,
            child: Container(
              width: 34,
              height: 34,
              decoration: BoxDecoration(
                color: active ? c.accentSoft : Colors.transparent,
                borderRadius: BorderRadius.circular(10),
                border: Border.all(
                  color: active
                      ? c.accent.withValues(alpha: 0.65)
                      : Colors.transparent,
                ),
              ),
              child: Stack(
                alignment: Alignment.center,
                children: [
                  Icon(
                    icon,
                    size: 18,
                    color: active ? c.accent : c.dim,
                  ),
                  if (showDot)
                    Positioned(
                      top: 6,
                      right: 6,
                      child: Container(
                        width: 6,
                        height: 6,
                        decoration: BoxDecoration(
                          color: dotColor ?? c.accent,
                          shape: BoxShape.circle,
                        ),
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

class _RailResizeHandle extends StatelessWidget {
  final Color color;
  final ValueChanged<double> onDragDelta;

  const _RailResizeHandle({
    required this.color,
    required this.onDragDelta,
  });

  @override
  Widget build(BuildContext context) {
    return MouseRegion(
      cursor: SystemMouseCursors.resizeColumn,
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onHorizontalDragUpdate: (details) => onDragDelta(details.delta.dx),
        child: SizedBox(
          width: 6,
          height: double.infinity,
          child: Center(
            child: Container(
              width: 1,
              height: double.infinity,
              color: color,
            ),
          ),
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
      shrinkWrap: true,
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
                session.snapshots == 0
                    ? 'None'
                    : (session.snapshots == 1
                        ? '1 saved'
                        : '${session.snapshots} saved'),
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

  Widget _metaRow(
    PulsarColors c,
    String label,
    String value, {
    bool mono = false,
  }) {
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
