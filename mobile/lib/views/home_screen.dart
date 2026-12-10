import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_svg/flutter_svg.dart';
import '../models/pulsar_models.dart';
import '../state/app_state.dart';
import '../theme/pulsar_theme.dart';
import '../theme/session_glyph.dart';
import 'global_inbox_view.dart';
import 'host_editor_sheet.dart';
import 'new_session_sheet.dart';
import 'session_detail_screen.dart';

class HomeScreen extends StatefulWidget {
  final AppState appState;
  final String? pendingPairCode;
  final VoidCallback onConsumedPairCode;

  const HomeScreen({
    super.key,
    required this.appState,
    this.pendingPairCode,
    required this.onConsumedPairCode,
  });

  @override
  State<HomeScreen> createState() => _HomeScreenState();
}

class _HomeScreenState extends State<HomeScreen> {
  final _searchController = TextEditingController();
  String _searchQuery = '';
  bool _showArchived = false;

  @override
  void initState() {
    super.initState();
    _maybeOpenPairLink();
  }

  @override
  void didUpdateWidget(covariant HomeScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.pendingPairCode != null &&
        widget.pendingPairCode != oldWidget.pendingPairCode) {
      _maybeOpenPairLink();
    }
  }

  void _maybeOpenPairLink() {
    final code = widget.pendingPairCode;
    if (code == null) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      widget.onConsumedPairCode();
      _openHostEditor(initialCode: code);
    });
  }

  @override
  void dispose() {
    _searchController.dispose();
    super.dispose();
  }

  Future<void> _openHostEditor({HostConfig? existing, String? initialCode}) async {
    await showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      backgroundColor: Colors.transparent,
      builder: (_) => HostEditorSheet(
        appState: widget.appState,
        existing: existing,
        initialCode: initialCode,
      ),
    );
  }

  Future<void> _openNewSession() async {
    final host = widget.appState.selectedHost;
    if (host == null) return;
    PulsarHaptics.tap();
    final created = await showModalBottomSheet<String>(
      context: context,
      isScrollControlled: true,
      backgroundColor: Colors.transparent,
      builder: (_) => NewSessionSheet(appState: widget.appState, host: host),
    );
    if (created != null && mounted) {
      _openDestination(SessionDestination(created), isWide: _isWide(context));
    }
  }

  bool _isWide(BuildContext context) => MediaQuery.sizeOf(context).width >= 760;

  void _openDestination(SidebarDestination dest, {required bool isWide}) {
    widget.appState.selectDestination(dest);
    if (!isWide) {
      final host = widget.appState.selectedHost;
      if (host == null) return;
      Navigator.of(context).push(
        MaterialPageRoute<void>(
          builder: (_) => dest is InboxDestination
              ? GlobalInboxScreen(appState: widget.appState, host: host)
              : SessionDetailScreen(
                  appState: widget.appState,
                  host: host,
                  sessionName: (dest as SessionDestination).sessionName,
                ),
        ),
      );
    }
  }

  Future<void> _promptRename(PulsarSession session) async {
    final controller = TextEditingController(text: session.title ?? session.name);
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
    final overlayStyle = c.isDark
        ? SystemUiOverlayStyle.light.copyWith(
            statusBarColor: Colors.transparent,
            systemNavigationBarColor: c.ink,
            systemNavigationBarIconBrightness: Brightness.light,
          )
        : SystemUiOverlayStyle.dark.copyWith(
            statusBarColor: Colors.transparent,
            systemNavigationBarColor: c.ink,
            systemNavigationBarIconBrightness: Brightness.dark,
          );

    return AnnotatedRegion<SystemUiOverlayStyle>(
      value: overlayStyle,
      child: ListenableBuilder(
        listenable: widget.appState,
        builder: (context, _) {
          final wide = _isWide(context);
          final toast = widget.appState.toastMessage;

          return Scaffold(
            body: PulsarBackdrop(
              child: Stack(
                children: [
                  if (wide)
                    Row(
                      children: [
                        SizedBox(
                          width: 360,
                          child: _buildSidebar(context, isWide: true),
                        ),
                        VerticalDivider(width: 1, color: c.border),
                        Expanded(child: _buildDetailPane(context)),
                      ],
                    )
                  else
                    _buildSidebar(context, isWide: false),
                  if (toast != null)
                    PulsarToastBanner(
                      text: toast,
                      isError: widget.appState.toastIsError,
                    ),
                ],
              ),
            ),
          );
        },
      ),
    );
  }

  Widget _buildDetailPane(BuildContext context) {
    final host = widget.appState.selectedHost;
    final dest = widget.appState.destination;
    if (host != null && dest is InboxDestination) {
      return GlobalInboxScreen(
        key: ValueKey('inbox-${host.id}'),
        appState: widget.appState,
        host: host,
        embedded: true,
      );
    }
    if (host != null && dest is SessionDestination) {
      return SessionDetailScreen(
        key: ValueKey('${host.id}-${dest.sessionName}'),
        appState: widget.appState,
        host: host,
        sessionName: dest.sessionName,
        embedded: true,
      );
    }

    final c = PulsarColors.of(context);
    final waiting = widget.appState.waitingSessions;
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(24),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            SvgPicture.asset(
              'assets/images/AgentsGlyph.svg',
              width: 96,
              height: 65,
            ),
            const SizedBox(height: 16),
            Text(
              'No session selected',
              style: PulsarFonts.displayStyle(size: 22, color: c.star),
            ),
            const SizedBox(height: 6),
            Text(
              'Select a session or Inbox from the sidebar.',
              textAlign: TextAlign.center,
              style: TextStyle(fontSize: 14, color: c.dim, height: 1.4),
            ),
            if (waiting.isNotEmpty) ...[
              const SizedBox(height: 18),
              FilledButton.icon(
                onPressed: widget.appState.jumpToNextWaiting,
                icon: const Icon(Icons.subdirectory_arrow_right, size: 18),
                label: const Text('Jump to waiting session'),
              ),
            ],
          ],
        ),
      ),
    );
  }

  Widget _buildSidebar(BuildContext context, {required bool isWide}) {
    final c = PulsarColors.of(context);
    final state = widget.appState;
    final query = _searchQuery.trim().toLowerCase();
    final filtered = query.isEmpty
        ? state.sessions
        : state.sessions.where((s) {
            return s.displayTitle.toLowerCase().contains(query) ||
                s.name.toLowerCase().contains(query) ||
                s.projectName.toLowerCase().contains(query) ||
                (s.agent?.toLowerCase().contains(query) ?? false);
          }).toList();

    final grouped = <String, List<PulsarSession>>{};
    for (final s in filtered) {
      grouped.putIfAbsent(s.projectName, () => []).add(s);
    }
    final sortedProjects = grouped.keys.toList()
      ..sort((a, b) {
        final aw = grouped[a]!.any((s) => s.state == SessionState.waiting);
        final bw = grouped[b]!.any((s) => s.state == SessionState.waiting);
        if (aw != bw) return aw ? -1 : 1;
        return a.toLowerCase().compareTo(b.toLowerCase());
      });

    return SafeArea(
      child: Column(
        children: [
          // Top Header
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 10, 8, 6),
            child: Row(
              children: [
                SvgPicture.asset(
                  'assets/images/AgentsGlyph.svg',
                  width: 33,
                  height: 22,
                ),
                const SizedBox(width: 10),
                Expanded(
                  child: Text(
                    'Pulsar Agents',
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: PulsarFonts.displayStyle(
                      size: 22,
                      weight: FontWeight.w700,
                      color: c.star,
                    ),
                  ),
                ),
                PopupMenuButton<ThemeMode>(
                  tooltip: 'Appearance',
                  icon: Icon(
                    switch (state.themeMode) {
                      ThemeMode.dark => Icons.dark_mode_outlined,
                      ThemeMode.light => Icons.light_mode_outlined,
                      ThemeMode.system => Icons.contrast,
                    },
                    color: c.dim,
                  ),
                  onSelected: (mode) {
                    PulsarHaptics.selection();
                    state.setThemeMode(mode);
                  },
                  itemBuilder: (_) => [
                    CheckedPopupMenuItem(
                      value: ThemeMode.system,
                      checked: state.themeMode == ThemeMode.system,
                      child: const Text('System'),
                    ),
                    CheckedPopupMenuItem(
                      value: ThemeMode.dark,
                      checked: state.themeMode == ThemeMode.dark,
                      child: const Text('Dark'),
                    ),
                    CheckedPopupMenuItem(
                      value: ThemeMode.light,
                      checked: state.themeMode == ThemeMode.light,
                      child: const Text('Light'),
                    ),
                  ],
                ),
                IconButton(
                  tooltip: 'New session',
                  onPressed: state.selectedHost == null ? null : _openNewSession,
                  icon: Icon(Icons.add_comment_outlined, color: c.accent),
                ),
              ],
            ),
          ),

          // Machine Strip (intrinsic height for Dynamic Type safety)
          _MachineStrip(
            hosts: state.hosts,
            selectedId: state.selectedHostId,
            stateFor: state.connectionStateFor,
            onSelect: (id) {
              PulsarHaptics.selection();
              state.selectHost(id);
            },
            onEdit: (host) => _openHostEditor(existing: host),
            onDelete: (host) => state.deleteHost(host),
            onAdd: () => _openHostEditor(),
          ),

          // Search box
          Padding(
            padding: const EdgeInsets.fromLTRB(14, 6, 14, 8),
            child: TextField(
              controller: _searchController,
              onChanged: (v) => setState(() => _searchQuery = v),
              style: TextStyle(fontSize: 14, color: c.star),
              decoration: InputDecoration(
                hintText: 'Sessions, projects, agents',
                prefixIcon: Icon(Icons.search, size: 19, color: c.dim),
                suffixIcon: _searchQuery.isNotEmpty
                    ? IconButton(
                        tooltip: 'Clear search',
                        icon: Icon(Icons.close, size: 18, color: c.dim),
                        onPressed: () {
                          _searchController.clear();
                          setState(() => _searchQuery = '');
                        },
                      )
                    : null,
                isDense: true,
                fillColor: c.card,
              ),
            ),
          ),

          // Main scrollable list
          Expanded(
            child: RefreshIndicator(
              color: c.accent,
              backgroundColor: c.elevated,
              onRefresh: () async {
                PulsarHaptics.tap();
                await state.refresh();
              },
              child: ListView(
                padding: const EdgeInsets.fromLTRB(14, 4, 14, 28),
                children: [
                  // Triage Strip
                  if (state.waitingSessions.isNotEmpty ||
                      state.waitingMessages.isNotEmpty) ...[
                    _TriageStrip(
                      waitingCount: state.waitingSessions.length,
                      messageCount: state.waitingMessages.length,
                      onNextWaiting: () {
                        state.jumpToNextWaiting();
                        if (!isWide && state.destination != null) {
                          _openDestination(state.destination!, isWide: false);
                        }
                      },
                      onOpenInbox: () => _openDestination(
                        const InboxDestination(),
                        isWide: isWide,
                      ),
                    ),
                    const SizedBox(height: 10),
                  ],

                  // Error banner (WCAG AA soft fill + high-contrast text, no edge stripe)
                  if (state.errorMessage != null) ...[
                    Container(
                      padding: const EdgeInsets.all(14),
                      decoration: BoxDecoration(
                        color: c.redSoft,
                        borderRadius: BorderRadius.circular(16),
                        border: Border.all(color: c.red.withValues(alpha: 0.45)),
                      ),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Row(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Icon(Icons.warning_amber_rounded, size: 19, color: c.red),
                              const SizedBox(width: 8),
                              Expanded(
                                child: Text(
                                  state.errorMessage!,
                                  style: TextStyle(
                                    fontSize: 13,
                                    color: c.red,
                                    fontWeight: FontWeight.w500,
                                  ),
                                ),
                              ),
                            ],
                          ),
                          const SizedBox(height: 8),
                          OutlinedButton.icon(
                            onPressed: () => state.refresh(),
                            icon: const Icon(Icons.refresh, size: 16),
                            label: const Text('Retry connection'),
                          ),
                        ],
                      ),
                    ),
                    const SizedBox(height: 10),
                  ],

                  // Global Inbox row
                  if (state.selectedHost != null) ...[
                    _GlobalInboxTile(
                      waitingCount: state.waitingMessages.length,
                      totalCount: state.messages.length,
                      selected: isWide && state.destination is InboxDestination,
                      onTap: () {
                        PulsarHaptics.selection();
                        _openDestination(const InboxDestination(), isWide: isWide);
                      },
                    ),
                    const SizedBox(height: 14),
                  ],

                  // Empty state
                  if (filtered.isEmpty && !state.isLoading && state.errorMessage == null)
                    Padding(
                      padding: const EdgeInsets.symmetric(vertical: 20, horizontal: 6),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            query.isEmpty
                                ? 'No active sessions'
                                : 'No sessions match "$query"',
                            style: PulsarFonts.displayStyle(size: 16, color: c.star),
                          ),
                          const SizedBox(height: 4),
                          Text(
                            query.isEmpty
                                ? 'Start a session here or on this machine to follow its terminal and changes.'
                                : 'Try a different session name, project, or agent.',
                            style: TextStyle(fontSize: 13, color: c.dim, height: 1.4),
                          ),
                        ],
                      ),
                    ),

                  // Project sections
                  for (final project in sortedProjects) ...[
                    Padding(
                      padding: const EdgeInsets.fromLTRB(6, 4, 6, 8),
                      child: Row(
                        children: [
                          Expanded(
                            child: Text(
                              project,
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: PulsarFonts.monoStyle(
                                size: 12,
                                weight: FontWeight.w700,
                                color: c.peri,
                              ),
                            ),
                          ),
                          Text(
                            '${grouped[project]!.length}',
                            style: PulsarFonts.monoStyle(
                              size: 11,
                              weight: FontWeight.w600,
                              color: c.dim,
                            ),
                          ),
                        ],
                      ),
                    ),
                    for (final session in grouped[project]!) ...[
                      _SessionCard(
                        session: session,
                        selected: isWide &&
                            state.destination == SessionDestination(session.name),
                        onTap: () {
                          PulsarHaptics.selection();
                          _openDestination(
                            SessionDestination(session.name),
                            isWide: isWide,
                          );
                        },
                        onRename: () => _promptRename(session),
                        onStop: session.state != SessionState.ended
                            ? () => state.stopSession(session)
                            : null,
                        onArchive: () => state.archiveSession(session),
                      ),
                      const SizedBox(height: 8),
                    ],
                    const SizedBox(height: 8),
                  ],

                  // Archived disclosure
                  if (state.archivedSessions.isNotEmpty && query.isEmpty) ...[
                    InkWell(
                      borderRadius: BorderRadius.circular(12),
                      onTap: () => setState(() => _showArchived = !_showArchived),
                      child: ConstrainedBox(
                        constraints: const BoxConstraints(minHeight: 44),
                        child: Padding(
                          padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 8),
                          child: Row(
                            children: [
                              Icon(
                                _showArchived
                                    ? Icons.keyboard_arrow_down
                                    : Icons.keyboard_arrow_right,
                                size: 20,
                                color: c.dim,
                              ),
                              const SizedBox(width: 6),
                              Icon(Icons.archive_outlined, size: 17, color: c.dim),
                              const SizedBox(width: 8),
                              Text(
                                'Archived (${state.archivedSessions.length})',
                                style: TextStyle(
                                  fontSize: 14,
                                  fontWeight: FontWeight.w600,
                                  color: c.dim,
                                ),
                              ),
                            ],
                          ),
                        ),
                      ),
                    ),
                    if (_showArchived)
                      for (final s in state.archivedSessions) ...[
                        _SessionCard(
                          session: s,
                          selected: isWide &&
                              state.destination == SessionDestination(s.name),
                          onTap: () => _openDestination(
                            SessionDestination(s.name),
                            isWide: isWide,
                          ),
                          onRename: () => _promptRename(s),
                          onUnarchive: () => state.unarchiveSession(s),
                        ),
                        const SizedBox(height: 8),
                      ],
                  ],
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }
}

// MARK: - Machine Strip

class _MachineStrip extends StatelessWidget {
  final List<HostConfig> hosts;
  final String? selectedId;
  final HostConnectionState Function(HostConfig) stateFor;
  final ValueChanged<String> onSelect;
  final ValueChanged<HostConfig> onEdit;
  final ValueChanged<HostConfig> onDelete;
  final VoidCallback onAdd;

  const _MachineStrip({
    required this.hosts,
    required this.selectedId,
    required this.stateFor,
    required this.onSelect,
    required this.onEdit,
    required this.onDelete,
    required this.onAdd,
  });

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    return SingleChildScrollView(
      scrollDirection: Axis.horizontal,
      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 6),
      child: Row(
        children: [
          for (final host in hosts) ...[
            _chip(context, host),
            const SizedBox(width: 8),
          ],
          Semantics(
            button: true,
            label: 'Pair a Pulsar machine',
            child: Material(
              color: Colors.transparent,
              child: InkWell(
                borderRadius: BorderRadius.circular(999),
                onTap: () {
                  PulsarHaptics.tap();
                  onAdd();
                },
                child: Container(
                  constraints: const BoxConstraints(minHeight: 46),
                  padding: const EdgeInsets.symmetric(horizontal: 15, vertical: 10),
                  decoration: BoxDecoration(
                    color: c.card,
                    borderRadius: BorderRadius.circular(999),
                    border: Border.all(color: c.accent.withValues(alpha: 0.55)),
                  ),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Icon(Icons.qr_code_scanner, size: 18, color: c.accent),
                      const SizedBox(width: 7),
                      Text(
                        'Pair',
                        style: TextStyle(
                          fontSize: 13,
                          fontWeight: FontWeight.w600,
                          color: c.accent,
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _chip(BuildContext context, HostConfig host) {
    final c = PulsarColors.of(context);
    final selected = host.id == selectedId;
    final conn = stateFor(host);

    return Semantics(
      button: true,
      selected: selected,
      label: '${host.label}, ${host.isDemo ? 'sample data' : host.hostname}',
      child: Material(
        color: Colors.transparent,
        child: InkWell(
          borderRadius: BorderRadius.circular(999),
          onTap: () => onSelect(host.id),
          onLongPress: host.isDemo ? null : () => _showHostMenu(context, host),
          child: Container(
            constraints: const BoxConstraints(minHeight: 46),
            padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
            decoration: BoxDecoration(
              color: selected ? c.accentSoft : c.card,
              borderRadius: BorderRadius.circular(999),
              border: Border.all(
                color: selected ? c.accent : c.border,
                width: selected ? 1.4 : 1,
              ),
            ),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                _connDot(c, conn),
                const SizedBox(width: 9),
                Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Text(
                          host.label,
                          style: TextStyle(
                            fontSize: 13,
                            fontWeight: FontWeight.w600,
                            color: selected ? c.star : c.dim,
                          ),
                        ),
                        if (host.hostKey != null) ...[
                          const SizedBox(width: 4),
                          Icon(Icons.verified_user, size: 13, color: c.green),
                        ],
                      ],
                    ),
                    Text(
                      host.isDemo ? 'sample data' : '${host.username}@${host.hostname}',
                      style: PulsarFonts.monoStyle(
                        size: 11,
                        color: selected ? c.dim : c.muted,
                      ),
                    ),
                  ],
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }

  Widget _connDot(PulsarColors c, HostConnectionState state) {
    switch (state.status) {
      case HostConnectionStatus.connected:
        return Container(
          width: 8,
          height: 8,
          decoration: BoxDecoration(color: c.green, shape: BoxShape.circle),
        );
      case HostConnectionStatus.connecting:
        return const SizedBox(
          width: 11,
          height: 11,
          child: CircularProgressIndicator(strokeWidth: 1.8),
        );
      case HostConnectionStatus.failed:
        return Container(
          width: 8,
          height: 8,
          decoration: BoxDecoration(color: c.red, shape: BoxShape.circle),
        );
      case HostConnectionStatus.idle:
        return Container(
          width: 8,
          height: 8,
          decoration: BoxDecoration(color: c.muted, shape: BoxShape.circle),
        );
    }
  }

  void _showHostMenu(BuildContext context, HostConfig host) {
    PulsarHaptics.tap();
    final c = PulsarColors.of(context);
    showModalBottomSheet<void>(
      context: context,
      builder: (ctx) => SafeArea(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            ListTile(
              leading: const Icon(Icons.edit_outlined),
              title: Text('Edit ${host.label}'),
              onTap: () {
                Navigator.pop(ctx);
                onEdit(host);
              },
            ),
            ListTile(
              leading: Icon(Icons.delete_outline, color: c.red),
              title: Text('Remove ${host.label}', style: TextStyle(color: c.red)),
              onTap: () {
                Navigator.pop(ctx);
                onDelete(host);
              },
            ),
          ],
        ),
      ),
    );
  }
}

// MARK: - Triage Strip

class _TriageStrip extends StatelessWidget {
  final int waitingCount;
  final int messageCount;
  final VoidCallback onNextWaiting;
  final VoidCallback onOpenInbox;

  const _TriageStrip({
    required this.waitingCount,
    required this.messageCount,
    required this.onNextWaiting,
    required this.onOpenInbox,
  });

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    return Wrap(
      spacing: 8,
      runSpacing: 8,
      children: [
        if (waitingCount > 0)
          Semantics(
            button: true,
            label: 'Jump to next waiting session ($waitingCount waiting)',
            child: Material(
              color: Colors.transparent,
              child: InkWell(
                borderRadius: BorderRadius.circular(999),
                onTap: onNextWaiting,
                child: Container(
                  constraints: const BoxConstraints(minHeight: 40),
                  padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
                  decoration: BoxDecoration(
                    color: c.accentSoft,
                    borderRadius: BorderRadius.circular(999),
                    border: Border.all(color: c.accent.withValues(alpha: 0.65)),
                  ),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Container(
                        width: 8,
                        height: 8,
                        decoration: BoxDecoration(color: c.accent, shape: BoxShape.circle),
                      ),
                      const SizedBox(width: 7),
                      Text(
                        '$waitingCount waiting',
                        style: TextStyle(
                          fontSize: 13,
                          fontWeight: FontWeight.w700,
                          color: c.accent,
                        ),
                      ),
                      const SizedBox(width: 5),
                      Icon(Icons.arrow_forward, size: 14, color: c.accent),
                    ],
                  ),
                ),
              ),
            ),
          ),
        if (messageCount > 0)
          Semantics(
            button: true,
            label: messageCount == 1
                ? 'Open Inbox (1 message waiting)'
                : 'Open Inbox ($messageCount messages waiting)',
            child: Material(
              color: Colors.transparent,
              child: InkWell(
                borderRadius: BorderRadius.circular(999),
                onTap: onOpenInbox,
                child: Container(
                  constraints: const BoxConstraints(minHeight: 40),
                  padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
                  decoration: BoxDecoration(
                    color: c.card,
                    borderRadius: BorderRadius.circular(999),
                    border: Border.all(color: c.violet.withValues(alpha: 0.6)),
                  ),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Icon(Icons.inbox_rounded, size: 15, color: c.violet),
                      const SizedBox(width: 6),
                      Text(
                        messageCount == 1 ? '1 message' : '$messageCount messages',
                        style: TextStyle(
                          fontSize: 13,
                          fontWeight: FontWeight.w600,
                          color: c.star,
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ),
      ],
    );
  }
}

// MARK: - Global Inbox Tile

class _GlobalInboxTile extends StatelessWidget {
  final int waitingCount;
  final int totalCount;
  final bool selected;
  final VoidCallback onTap;

  const _GlobalInboxTile({
    required this.waitingCount,
    required this.totalCount,
    required this.selected,
    required this.onTap,
  });

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    return Semantics(
      button: true,
      selected: selected,
      label: 'Inbox, $waitingCount waiting, $totalCount total',
      child: Material(
        color: Colors.transparent,
        child: InkWell(
          borderRadius: BorderRadius.circular(16),
          onTap: onTap,
          child: Container(
            padding: const EdgeInsets.symmetric(horizontal: 13, vertical: 11),
            decoration: BoxDecoration(
              color: selected ? c.accentSoft : c.card,
              borderRadius: BorderRadius.circular(16),
              border: Border.all(
                color: selected ? c.accent : c.border,
                width: selected ? 1.4 : 1,
              ),
            ),
            child: Row(
              children: [
                Container(
                  width: 40,
                  height: 40,
                  decoration: BoxDecoration(
                    color: waitingCount > 0 ? c.accentSoft : c.deep,
                    borderRadius: BorderRadius.circular(12),
                  ),
                  child: Icon(
                    waitingCount > 0 ? Icons.inbox_rounded : Icons.inbox_outlined,
                    size: 20,
                    color: waitingCount > 0 ? c.accent : c.violet,
                  ),
                ),
                const SizedBox(width: 12),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        'Inbox',
                        style: PulsarFonts.displayStyle(size: 16, color: c.star),
                      ),
                      Text(
                        waitingCount > 0
                            ? (waitingCount == 1
                                ? '1 message waiting'
                                : '$waitingCount messages waiting')
                            : (totalCount == 0
                                ? 'No messages'
                                : (totalCount == 1
                                    ? '1 message'
                                    : '$totalCount messages')),
                        style: TextStyle(
                          fontSize: 12,
                          fontWeight: waitingCount > 0 ? FontWeight.w600 : FontWeight.w400,
                          color: waitingCount > 0 ? c.accent : c.dim,
                        ),
                      ),
                    ],
                  ),
                ),
                if (waitingCount > 0)
                  Container(
                    padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 3),
                    decoration: BoxDecoration(
                      color: c.accentSoft,
                      borderRadius: BorderRadius.circular(999),
                      border: Border.all(color: c.accent.withValues(alpha: 0.45)),
                    ),
                    child: Text(
                      '$waitingCount',
                      style: PulsarFonts.monoStyle(
                        size: 11,
                        weight: FontWeight.w700,
                        color: c.accent,
                      ),
                    ),
                  ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

// MARK: - Session Card

class _SessionCard extends StatelessWidget {
  final PulsarSession session;
  final bool selected;
  final VoidCallback onTap;
  final VoidCallback onRename;
  final VoidCallback? onStop;
  final VoidCallback? onArchive;
  final VoidCallback? onUnarchive;

  const _SessionCard({
    required this.session,
    required this.selected,
    required this.onTap,
    required this.onRename,
    this.onStop,
    this.onArchive,
    this.onUnarchive,
  });

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    final isWaiting = session.state == SessionState.waiting;
    final isEnded = session.state == SessionState.ended;

    return Semantics(
      button: true,
      selected: selected,
      label: '${session.displayTitle}, ${session.agent ?? 'agent'}, ${session.statusPhrase}',
      child: Material(
        color: Colors.transparent,
        child: InkWell(
          borderRadius: BorderRadius.circular(16),
          onTap: onTap,
          onLongPress: () => _showActions(context),
          child: Container(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 11),
            decoration: BoxDecoration(
              color: selected
                  ? c.accentSoft
                  : (isEnded ? c.surface : c.card),
              borderRadius: BorderRadius.circular(16),
              border: Border.all(
                color: selected
                    ? c.accent
                    : isWaiting
                        ? c.accent.withValues(alpha: 0.45)
                        : c.border,
                width: selected ? 1.4 : 1,
              ),
            ),
            child: Row(
              children: [
                SessionGlyph(
                  seed: session.iconSeed,
                  state: session.state,
                  size: 38,
                ),
                const SizedBox(width: 11),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Row(
                        children: [
                          Flexible(
                            child: Text(
                              session.displayTitle,
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: PulsarFonts.displayStyle(
                                size: 15,
                                color: isEnded ? c.dim : c.star,
                              ),
                            ),
                          ),
                          if (isWaiting) ...[
                            const SizedBox(width: 6),
                            Container(
                              padding: const EdgeInsets.symmetric(
                                horizontal: 7,
                                vertical: 2,
                              ),
                              decoration: BoxDecoration(
                                color: c.accentSoft,
                                borderRadius: BorderRadius.circular(999),
                              ),
                              child: Text(
                                session.statusPhrase,
                                style: PulsarFonts.monoStyle(
                                  size: 10,
                                  weight: FontWeight.w700,
                                  color: c.accent,
                                ),
                              ),
                            ),
                          ],
                        ],
                      ),
                      const SizedBox(height: 4),
                      Row(
                        children: [
                          if (session.agent != null) ...[
                            Text(
                              session.agent!,
                              style: PulsarFonts.monoStyle(
                                size: 11,
                                weight: FontWeight.w500,
                                color: c.peri,
                              ),
                            ),
                            const SizedBox(width: 6),
                          ],
                          if (session.isWorktree) ...[
                            Icon(Icons.account_tree_outlined, size: 13, color: c.dim),
                            const SizedBox(width: 5),
                          ],
                          if (session.isSandboxed) ...[
                            Icon(Icons.shield_outlined, size: 13, color: c.dim),
                            const SizedBox(width: 5),
                          ],
                          if (session.usage?.contextPercent != null) ...[
                            ContextMeterBar(percent: session.usage!.contextPercent!),
                            const SizedBox(width: 6),
                          ],
                          if (session.lastActiveDate != null)
                            Flexible(
                              child: Text(
                                formatRelativeTime(session.lastActiveDate!),
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: TextStyle(fontSize: 11, color: c.muted),
                              ),
                            ),
                        ],
                      ),
                    ],
                  ),
                ),
                const SizedBox(width: 6),
                Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    if (session.staged > 0) ...[
                      Container(
                        padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
                        decoration: BoxDecoration(
                          color: c.accentSoft,
                          borderRadius: BorderRadius.circular(999),
                        ),
                        child: Text(
                          '${session.staged}',
                          style: PulsarFonts.monoStyle(
                            size: 11,
                            weight: FontWeight.w700,
                            color: c.accent,
                          ),
                        ),
                      ),
                      const SizedBox(width: 6),
                    ],
                    if (isWaiting)
                      Container(
                        width: 9,
                        height: 9,
                        decoration: BoxDecoration(color: c.accent, shape: BoxShape.circle),
                      )
                    else if (session.state == SessionState.running)
                      Container(
                        width: 8,
                        height: 8,
                        decoration: BoxDecoration(color: c.green, shape: BoxShape.circle),
                      ),
                  ],
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }

  void _showActions(BuildContext context) {
    PulsarHaptics.tap();
    final c = PulsarColors.of(context);
    showModalBottomSheet<void>(
      context: context,
      builder: (ctx) => SafeArea(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            ListTile(
              leading: const Icon(Icons.edit_outlined),
              title: const Text('Rename session'),
              onTap: () {
                Navigator.pop(ctx);
                onRename();
              },
            ),
            if (onStop != null)
              ListTile(
                leading: Icon(Icons.stop_circle_outlined, color: c.red),
                title: Text('Stop session', style: TextStyle(color: c.red)),
                onTap: () {
                  Navigator.pop(ctx);
                  onStop!();
                },
              ),
            if (onArchive != null)
              ListTile(
                leading: const Icon(Icons.archive_outlined),
                title: const Text('Archive session'),
                onTap: () {
                  Navigator.pop(ctx);
                  onArchive!();
                },
              ),
            if (onUnarchive != null)
              ListTile(
                leading: const Icon(Icons.unarchive_outlined),
                title: const Text('Restore session'),
                onTap: () {
                  Navigator.pop(ctx);
                  onUnarchive!();
                },
              ),
          ],
        ),
      ),
    );
  }
}
