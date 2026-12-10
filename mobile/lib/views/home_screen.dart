import 'package:flutter/material.dart';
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
            helperText: 'Shown in the sidebar and notifications for ${session.name}.',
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
    return ListenableBuilder(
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
                      VerticalDivider(
                        width: 1,
                        color: PulsarColors.of(context).muted.withValues(alpha: 0.18),
                      ),
                      Expanded(child: _buildDetailPane(context)),
                    ],
                  )
                else
                  _buildSidebar(context, isWide: false),
                if (toast != null) PulsarToastBanner(text: toast),
              ],
            ),
          ),
        );
      },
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
              'Pick a session from the sidebar, check your Inbox, or start a new one.',
              textAlign: TextAlign.center,
              style: TextStyle(fontSize: 14, color: c.muted),
            ),
            if (waiting.isNotEmpty) ...[
              const SizedBox(height: 18),
              FilledButton.icon(
                onPressed: () {
                  widget.appState.jumpToNextWaiting();
                },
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
            padding: const EdgeInsets.fromLTRB(16, 10, 10, 6),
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
                IconButton(
                  tooltip: 'New session',
                  onPressed: state.selectedHost == null ? null : _openNewSession,
                  icon: Icon(Icons.add_comment_outlined, color: c.accent),
                ),
              ],
            ),
          ),

          // Machine Strip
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
            padding: const EdgeInsets.fromLTRB(14, 6, 14, 6),
            child: TextField(
              controller: _searchController,
              onChanged: (v) => setState(() => _searchQuery = v),
              style: TextStyle(fontSize: 14, color: c.star),
              decoration: InputDecoration(
                hintText: 'Sessions, projects, agents',
                hintStyle: TextStyle(color: c.muted, fontSize: 14),
                prefixIcon: Icon(Icons.search, size: 18, color: c.muted),
                suffixIcon: _searchQuery.isNotEmpty
                    ? IconButton(
                        icon: Icon(Icons.close, size: 16, color: c.muted),
                        onPressed: () {
                          _searchController.clear();
                          setState(() => _searchQuery = '');
                        },
                      )
                    : null,
                isDense: true,
                filled: true,
                fillColor: c.card.withValues(alpha: c.isDark ? 0.55 : 0.78),
                border: OutlineInputBorder(
                  borderRadius: BorderRadius.circular(14),
                  borderSide: BorderSide.none,
                ),
              ),
            ),
          ),

          // Main scrollable list
          Expanded(
            child: RefreshIndicator(
              color: c.accent,
              onRefresh: () async {
                PulsarHaptics.tap();
                await state.refresh();
              },
              child: ListView(
                padding: const EdgeInsets.fromLTRB(14, 4, 14, 24),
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

                  // Error banner
                  if (state.errorMessage != null) ...[
                    Container(
                      padding: const EdgeInsets.all(12),
                      decoration: BoxDecoration(
                        color: c.red.withValues(alpha: 0.14),
                        borderRadius: BorderRadius.circular(14),
                      ),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Row(
                            children: [
                              Icon(Icons.warning_amber_rounded, size: 18, color: c.red),
                              const SizedBox(width: 8),
                              Expanded(
                                child: Text(
                                  state.errorMessage!,
                                  style: TextStyle(fontSize: 12, color: c.red),
                                ),
                              ),
                            ],
                          ),
                          const SizedBox(height: 6),
                          TextButton(
                            onPressed: () => state.refresh(),
                            child: const Text('Retry connection'),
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
                    const SizedBox(height: 12),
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
                            style: PulsarFonts.displayStyle(size: 15, color: c.star),
                          ),
                          const SizedBox(height: 4),
                          Text(
                            query.isEmpty
                                ? 'Start an agent on this machine to watch its terminal and diffs here.'
                                : 'Try a different session name, project, or agent.',
                            style: TextStyle(fontSize: 13, color: c.muted),
                          ),
                        ],
                      ),
                    ),

                  // Project sections
                  for (final project in sortedProjects) ...[
                    Padding(
                      padding: const EdgeInsets.fromLTRB(6, 6, 6, 6),
                      child: Row(
                        children: [
                          Text(
                            project,
                            style: PulsarFonts.monoStyle(
                              size: 12,
                              weight: FontWeight.w600,
                              color: c.peri,
                            ),
                          ),
                          const Spacer(),
                          Text(
                            '${grouped[project]!.length}',
                            style: PulsarFonts.monoStyle(size: 11, color: c.muted),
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
                      const SizedBox(height: 6),
                    ],
                    const SizedBox(height: 8),
                  ],

                  // Archived disclosure
                  if (state.archivedSessions.isNotEmpty && query.isEmpty) ...[
                    InkWell(
                      borderRadius: BorderRadius.circular(12),
                      onTap: () => setState(() => _showArchived = !_showArchived),
                      child: Padding(
                        padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 10),
                        child: Row(
                          children: [
                            Icon(
                              _showArchived
                                  ? Icons.keyboard_arrow_down
                                  : Icons.keyboard_arrow_right,
                              size: 18,
                              color: c.muted,
                            ),
                            const SizedBox(width: 6),
                            Icon(Icons.archive_outlined, size: 16, color: c.muted),
                            const SizedBox(width: 6),
                            Text(
                              'Archived (${state.archivedSessions.length})',
                              style: TextStyle(
                                fontSize: 13,
                                fontWeight: FontWeight.w600,
                                color: c.muted,
                              ),
                            ),
                          ],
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
                        const SizedBox(height: 6),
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
    return SizedBox(
      height: 58,
      child: ListView(
        scrollDirection: Axis.horizontal,
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 4),
        children: [
          for (final host in hosts) ...[
            _chip(context, host),
            const SizedBox(width: 8),
          ],
          GestureDetector(
            onTap: () {
              PulsarHaptics.tap();
              onAdd();
            },
            child: PulsarGlass(
              borderRadius: 999,
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Icon(Icons.qr_code_scanner, size: 17, color: c.accent),
                  const SizedBox(width: 6),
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
        ],
      ),
    );
  }

  Widget _chip(BuildContext context, HostConfig host) {
    final c = PulsarColors.of(context);
    final selected = host.id == selectedId;
    final conn = stateFor(host);

    return GestureDetector(
      onTap: () => onSelect(host.id),
      onLongPress: host.isDemo
          ? null
          : () => _showHostMenu(context, host),
      child: PulsarGlass(
        borderRadius: 999,
        tint: selected ? c.accent.withValues(alpha: 0.24) : null,
        borderColor: selected ? c.accent.withValues(alpha: 0.65) : null,
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 7),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            _connDot(c, conn),
            const SizedBox(width: 8),
            Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisAlignment: MainAxisAlignment.center,
              children: [
                Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(
                      host.label,
                      style: TextStyle(
                        fontSize: 13,
                        fontWeight: FontWeight.w600,
                        color: selected ? c.star : c.muted,
                      ),
                    ),
                    if (host.hostKey != null) ...[
                      const SizedBox(width: 4),
                      Icon(Icons.verified_user, size: 12, color: c.green),
                    ],
                  ],
                ),
                Text(
                  host.isDemo ? 'sample data' : '${host.username}@${host.hostname}',
                  style: PulsarFonts.monoStyle(size: 10, color: c.muted),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }

  Widget _connDot(PulsarColors c, HostConnectionState state) {
    switch (state.status) {
      case HostConnectionStatus.connected:
        return Container(
          width: 7,
          height: 7,
          decoration: BoxDecoration(color: c.green, shape: BoxShape.circle),
        );
      case HostConnectionStatus.connecting:
        return const SizedBox(
          width: 10,
          height: 10,
          child: CircularProgressIndicator(strokeWidth: 1.5),
        );
      case HostConnectionStatus.failed:
        return Container(
          width: 7,
          height: 7,
          decoration: BoxDecoration(color: c.red, shape: BoxShape.circle),
        );
      case HostConnectionStatus.idle:
        return Container(
          width: 7,
          height: 7,
          decoration: BoxDecoration(
            color: c.muted.withValues(alpha: 0.5),
            shape: BoxShape.circle,
          ),
        );
    }
  }

  void _showHostMenu(BuildContext context, HostConfig host) {
    PulsarHaptics.tap();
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
              leading: Icon(Icons.delete_outline, color: PulsarColors.of(ctx).red),
              title: Text(
                'Remove ${host.label}',
                style: TextStyle(color: PulsarColors.of(ctx).red),
              ),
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
          GestureDetector(
            onTap: onNextWaiting,
            child: PulsarGlass(
              borderRadius: 999,
              tint: c.accent.withValues(alpha: 0.22),
              borderColor: c.accent.withValues(alpha: 0.45),
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Container(
                    width: 7,
                    height: 7,
                    decoration: BoxDecoration(color: c.accent, shape: BoxShape.circle),
                  ),
                  const SizedBox(width: 7),
                  Text(
                    '$waitingCount waiting',
                    style: TextStyle(
                      fontSize: 13,
                      fontWeight: FontWeight.w600,
                      color: c.star,
                    ),
                  ),
                  const SizedBox(width: 5),
                  Icon(Icons.arrow_forward, size: 13, color: c.accent),
                ],
              ),
            ),
          ),
        if (messageCount > 0)
          GestureDetector(
            onTap: onOpenInbox,
            child: PulsarGlass(
              borderRadius: 999,
              tint: c.violet.withValues(alpha: 0.2),
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Icon(Icons.inbox_rounded, size: 14, color: c.violet),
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
    return InkWell(
      borderRadius: BorderRadius.circular(16),
      onTap: onTap,
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
        decoration: BoxDecoration(
          color: selected
              ? c.accent.withValues(alpha: 0.18)
              : c.card.withValues(alpha: c.isDark ? 0.58 : 0.82),
          borderRadius: BorderRadius.circular(16),
          border: Border.all(
            color: selected
                ? c.accent.withValues(alpha: 0.55)
                : c.muted.withValues(alpha: 0.12),
          ),
        ),
        child: Row(
          children: [
            Container(
              width: 38,
              height: 38,
              decoration: BoxDecoration(
                color: c.violet.withValues(alpha: 0.2),
                borderRadius: BorderRadius.circular(11),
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
                        ? '$waitingCount waiting to pass on'
                        : '$totalCount total',
                    style: TextStyle(
                      fontSize: 12,
                      color: waitingCount > 0 ? c.accent : c.muted,
                    ),
                  ),
                ],
              ),
            ),
            if (waitingCount > 0)
              Container(
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
                decoration: BoxDecoration(
                  color: c.accent.withValues(alpha: 0.22),
                  borderRadius: BorderRadius.circular(999),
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

    return InkWell(
      borderRadius: BorderRadius.circular(16),
      onTap: onTap,
      onLongPress: () => _showActions(context),
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
        decoration: BoxDecoration(
          color: selected
              ? c.accent.withValues(alpha: 0.18)
              : c.card.withValues(alpha: isEnded ? 0.38 : (c.isDark ? 0.62 : 0.85)),
          borderRadius: BorderRadius.circular(16),
          border: Border.all(
            color: selected
                ? c.accent.withValues(alpha: 0.55)
                : c.muted.withValues(alpha: 0.12),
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
                            color: isEnded ? c.muted : c.star,
                          ),
                        ),
                      ),
                      if (isWaiting) ...[
                        const SizedBox(width: 6),
                        Container(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 6,
                            vertical: 2,
                          ),
                          decoration: BoxDecoration(
                            color: c.accent.withValues(alpha: 0.16),
                            borderRadius: BorderRadius.circular(999),
                          ),
                          child: Text(
                            session.statusPhrase,
                            style: PulsarFonts.monoStyle(
                              size: 10,
                              weight: FontWeight.w600,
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
                          style: PulsarFonts.monoStyle(size: 11, color: c.peri),
                        ),
                        const SizedBox(width: 6),
                      ],
                      if (session.isWorktree) ...[
                        Icon(Icons.account_tree_outlined, size: 12, color: c.muted),
                        const SizedBox(width: 5),
                      ],
                      if (session.isSandboxed) ...[
                        Icon(Icons.shield_outlined, size: 12, color: c.muted),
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
                      color: c.accent.withValues(alpha: 0.2),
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
                    width: 8,
                    height: 8,
                    decoration: BoxDecoration(color: c.accent, shape: BoxShape.circle),
                  )
                else if (session.state == SessionState.running)
                  Container(
                    width: 7,
                    height: 7,
                    decoration: BoxDecoration(color: c.green, shape: BoxShape.circle),
                  ),
              ],
            ),
          ],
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
                title: const Text('Unarchive session'),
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
