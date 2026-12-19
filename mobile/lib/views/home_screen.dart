import 'package:material_ui/material_ui.dart';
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
  final _searchFocus = FocusNode();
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
    _searchFocus.dispose();
    super.dispose();
  }

  bool _isWide(BuildContext context) => MediaQuery.sizeOf(context).width >= 760;

  Future<void> _openHostEditor({HostConfig? existing, String? initialCode}) async {
    if (_isWide(context)) {
      await showDialog<void>(
        context: context,
        builder: (_) => Dialog(
          backgroundColor: Colors.transparent,
          insetPadding: const EdgeInsets.all(24),
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 520, maxHeight: 680),
            child: HostEditorSheet(
              appState: widget.appState,
              existing: existing,
              initialCode: initialCode,
              asDialog: true,
            ),
          ),
        ),
      );
      return;
    }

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
    if (_isWide(context)) {
      widget.appState.selectDestination(const LauncherDestination());
      return;
    }

    final created = await showModalBottomSheet<String>(
      context: context,
      isScrollControlled: true,
      backgroundColor: Colors.transparent,
      builder: (_) => NewSessionSheet(appState: widget.appState, host: host),
    );
    if (created != null && mounted) {
      _openDestination(
        SessionDestination(created, hostId: host.id),
        isWide: _isWide(context),
      );
    }
  }

  void _openDestination(SidebarDestination dest, {required bool isWide}) {
    widget.appState.selectDestination(dest);
    if (!isWide) {
      if (dest is InboxDestination) {
        final host = widget.appState.allHostsMode
            ? null
            : widget.appState.selectedHost;
        Navigator.of(context).push(
          MaterialPageRoute<void>(
            builder: (_) => GlobalInboxScreen(
              appState: widget.appState,
              host: host,
            ),
          ),
        );
      } else if (dest is SessionDestination) {
        final host = widget.appState.hostForDestination(dest);
        if (host == null) return;
        Navigator.of(context).push(
          MaterialPageRoute<void>(
            builder: (_) => SessionDetailScreen(
              appState: widget.appState,
              host: host,
              sessionName: dest.sessionName,
            ),
          ),
        );
      }
    }
  }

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

  void _focusSearch() {
    if (widget.appState.sidebarCompact) {
      widget.appState.setSidebarCompact(false);
    }
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _searchFocus.requestFocus();
    });
  }

  void _toggleActiveShell() {
    final dest = widget.appState.destination;
    if (dest is! SessionDestination) return;
    final host = widget.appState.hostForDestination(dest);
    if (host == null) return;
    widget.appState.toggleShell(host.id, dest.sessionName);
  }

  void _toggleActiveRail() {
    if (widget.appState.destination is! SessionDestination) return;
    widget.appState.toggleRail();
  }

  Map<ShortcutActivator, VoidCallback> _tabletShortcuts() {
    final state = widget.appState;
    return {
      // Changes / Inbox rail
      const SingleActivator(
        LogicalKeyboardKey.keyD,
        meta: true,
        shift: true,
      ): _toggleActiveRail,
      const SingleActivator(
        LogicalKeyboardKey.keyD,
        control: true,
        shift: true,
      ): _toggleActiveRail,

      // Compact sidebar toggle
      const SingleActivator(LogicalKeyboardKey.keyB, meta: true): () =>
          state.toggleSidebarCompact(),
      const SingleActivator(
        LogicalKeyboardKey.keyB,
        control: true,
        shift: true,
      ): () => state.toggleSidebarCompact(),

      // Search focus
      const SingleActivator(LogicalKeyboardKey.keyK, meta: true): _focusSearch,
      const SingleActivator(
        LogicalKeyboardKey.keyK,
        control: true,
        shift: true,
      ): _focusSearch,

      // Inline New Session launcher
      const SingleActivator(LogicalKeyboardKey.keyN, meta: true): () {
        if (state.selectedHost != null) {
          state.selectDestination(const LauncherDestination());
        }
      },
      const SingleActivator(
        LogicalKeyboardKey.keyN,
        control: true,
        shift: true,
      ): () {
        if (state.selectedHost != null) {
          state.selectDestination(const LauncherDestination());
        }
      },

      // Global Inbox
      const SingleActivator(LogicalKeyboardKey.keyI, meta: true): () =>
          state.selectDestination(const InboxDestination()),
      const SingleActivator(
        LogicalKeyboardKey.keyI,
        control: true,
        shift: true,
      ): () => state.selectDestination(const InboxDestination()),

      // Integrated bottom shell split
      const SingleActivator(LogicalKeyboardKey.backquote, meta: true):
          _toggleActiveShell,
      const SingleActivator(LogicalKeyboardKey.backquote, control: true):
          _toggleActiveShell,

      // Terminal text zoom
      const SingleActivator(LogicalKeyboardKey.equal, meta: true): () =>
          state.setTerminalFontSize(state.terminalFontSize + 1),
      const SingleActivator(LogicalKeyboardKey.equal, control: true): () =>
          state.setTerminalFontSize(state.terminalFontSize + 1),
      const SingleActivator(LogicalKeyboardKey.minus, meta: true): () =>
          state.setTerminalFontSize(state.terminalFontSize - 1),
      const SingleActivator(LogicalKeyboardKey.minus, control: true): () =>
          state.setTerminalFontSize(state.terminalFontSize - 1),
      const SingleActivator(LogicalKeyboardKey.digit0, meta: true): () =>
          state.setTerminalFontSize(13.0),
      const SingleActivator(LogicalKeyboardKey.digit0, control: true): () =>
          state.setTerminalFontSize(13.0),
    };
  }

  String _groupKeyFor(PulsarSession session, {required bool multiHost}) {
    if (multiHost && session.hostId != null) {
      return '${session.hostId}::${session.projectName}';
    }
    return session.projectName;
  }

  String _groupTitleFor(PulsarSession session, {required bool multiHost}) {
    if (multiHost && session.hostLabel != null && session.hostLabel!.isNotEmpty) {
      return '${session.projectName} · ${session.hostLabel}';
    }
    return session.projectName;
  }

  bool _isSessionSelected(PulsarSession session, AppState state) {
    final dest = state.destination;
    if (dest is! SessionDestination) return false;
    if (dest.sessionName != session.name) return false;
    if (dest.hostId == null || session.hostId == null) return true;
    return dest.hostId == session.hostId;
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
          final compactSidebar = wide && widget.appState.sidebarCompact;

          Widget body = PulsarBackdrop(
            child: Stack(
              children: [
                if (wide)
                  Row(
                    children: [
                      AnimatedContainer(
                        duration: const Duration(milliseconds: 180),
                        curve: Curves.easeOutCubic,
                        width: compactSidebar ? 68 : 304,
                        child: ClipRect(
                          child: OverflowBox(
                            alignment: Alignment.topLeft,
                            minWidth: compactSidebar ? 68 : 304,
                            maxWidth: compactSidebar ? 68 : 304,
                            child: compactSidebar
                                ? _buildCompactSidebar(context)
                                : _buildSidebar(context, isWide: true),
                          ),
                        ),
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
          );

          if (wide) {
            body = CallbackShortcuts(
              bindings: _tabletShortcuts(),
              child: Focus(
                autofocus: true,
                child: body,
              ),
            );
          }

          return Scaffold(body: body);
        },
      ),
    );
  }

  Widget _buildDetailPane(BuildContext context) {
    final state = widget.appState;
    final host = state.selectedHost;
    final dest = state.destination;

    if (dest is InboxDestination && (host != null || state.allHostsMode)) {
      return GlobalInboxScreen(
        key: ValueKey('inbox-${state.allHostsMode ? "all" : host!.id}'),
        appState: state,
        host: state.allHostsMode ? null : host,
        embedded: true,
      );
    }

    if (dest is SessionDestination) {
      final targetHost = state.hostForDestination(dest);
      if (targetHost != null) {
        return SessionDetailScreen(
          key: ValueKey('${targetHost.id}-${dest.sessionName}'),
          appState: state,
          host: targetHost,
          sessionName: dest.sessionName,
          embedded: true,
        );
      }
    }

    if (dest is LauncherDestination && host != null) {
      return NewSessionLauncher(
        key: ValueKey('launcher-${host.id}'),
        appState: state,
        initialHost: host,
        onCreated: (sessionDest) => state.selectDestination(sessionDest),
        onCancel: () => state.selectDestination(null),
      );
    }

    final c = PulsarColors.of(context);
    if (state.hosts.isEmpty) {
      return _buildOnboardingHero(c);
    }
    final waiting = state.waitingSessions;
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
            const SizedBox(height: 18),
            Wrap(
              spacing: 10,
              runSpacing: 10,
              alignment: WrapAlignment.center,
              children: [
                if (waiting.isNotEmpty)
                  FilledButton.icon(
                    onPressed: state.jumpToNextWaiting,
                    icon: const Icon(Icons.subdirectory_arrow_right, size: 18),
                    label: const Text('Jump to waiting session'),
                  ),
                if (host != null)
                  OutlinedButton.icon(
                    onPressed: () =>
                        state.selectDestination(const LauncherDestination()),
                    icon: const Icon(Icons.add, size: 18),
                    label: const Text('New session'),
                  ),
              ],
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildOnboardingHero(PulsarColors c) {
    return Center(
      child: SingleChildScrollView(
        padding: const EdgeInsets.symmetric(horizontal: 28, vertical: 24),
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 360),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              SvgPicture.asset(
                'assets/images/AgentsGlyph.svg',
                width: 88,
                height: 60,
              ),
              const SizedBox(height: 18),
              Text(
                'Pair a Pulsar machine',
                textAlign: TextAlign.center,
                style: PulsarFonts.displayStyle(size: 22, color: c.star),
              ),
              const SizedBox(height: 8),
              Text(
                'Run pulsar agent pair on your desktop and scan the QR code, or add an SSH host by hand.',
                textAlign: TextAlign.center,
                style: TextStyle(fontSize: 14, color: c.dim, height: 1.45),
              ),
              const SizedBox(height: 22),
              FilledButton.icon(
                key: const ValueKey('onboarding-pair-button'),
                onPressed: _openHostEditor,
                icon: const Icon(Icons.qr_code_scanner, size: 18),
                label: const Text('Pair a machine'),
              ),
              const SizedBox(height: 8),
              TextButton(
                key: const ValueKey('onboarding-demo-button'),
                onPressed: () {
                  PulsarHaptics.selection();
                  widget.appState.setDemoMode(true);
                },
                child: Text(
                  'Try demo mode',
                  style: TextStyle(
                    fontFamily: PulsarFonts.display,
                    fontSize: 13,
                    color: c.dim,
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  // MARK: - Compact 68dp Tablet Sidebar Rail

  Widget _buildCompactSidebar(BuildContext context) {
    final c = PulsarColors.of(context);
    final state = widget.appState;
    final inboxSelected = state.destination is InboxDestination;
    final launcherSelected = state.destination is LauncherDestination;
    final waitingMsgCount = state.waitingMessages.length;

    return SafeArea(
      key: const ValueKey('pulsar-compact-sidebar'),
      child: Column(
        children: [
          const SizedBox(height: 8),
          Tooltip(
            message: 'Expand sidebar (Cmd/Ctrl+Shift+B)',
            child: IconButton(
              key: const ValueKey('sidebar-collapse-toggle'),
              onPressed: () {
                PulsarHaptics.selection();
                state.setSidebarCompact(false);
              },
              icon: Icon(Icons.view_sidebar_outlined, size: 20, color: c.dim),
            ),
          ),
          const SizedBox(height: 4),
          _CompactRailButton(
            tooltip: 'New session',
            selected: launcherSelected,
            onTap: state.selectedHost == null
                ? null
                : () {
                    PulsarHaptics.selection();
                    state.selectDestination(const LauncherDestination());
                  },
            child: Icon(
              Icons.add,
              size: 20,
              color: launcherSelected ? c.accent : c.star,
            ),
          ),
          const SizedBox(height: 6),
          _CompactRailButton(
            tooltip: waitingMsgCount > 0
                ? 'Inbox ($waitingMsgCount waiting)'
                : 'Inbox',
            selected: inboxSelected,
            badgeDot: waitingMsgCount > 0,
            badgeColor: c.accent,
            onTap: () {
              PulsarHaptics.selection();
              state.selectDestination(const InboxDestination());
            },
            child: Icon(
              waitingMsgCount > 0 ? Icons.inbox_rounded : Icons.inbox_outlined,
              size: 20,
              color: inboxSelected || waitingMsgCount > 0 ? c.accent : c.dim,
            ),
          ),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
            child: Divider(height: 1, color: c.border),
          ),
          Expanded(
            child: ListView.separated(
              padding: const EdgeInsets.symmetric(vertical: 4),
              itemCount: state.sessions.length,
              separatorBuilder: (_, __) => const SizedBox(height: 6),
              itemBuilder: (context, index) {
                final s = state.sessions[index];
                final selected = _isSessionSelected(s, state);
                final isWaiting = s.state == SessionState.waiting;
                final isRunning = s.state == SessionState.running;
                return Center(
                  child: _CompactRailButton(
                    tooltip: '${s.displayTitle} · ${s.statusPhrase}',
                    selected: selected,
                    badgeDot: isWaiting || isRunning,
                    badgeColor: isWaiting ? c.accent : c.green,
                    onTap: () {
                      PulsarHaptics.selection();
                      state.selectDestination(
                        SessionDestination(s.name, hostId: s.hostId),
                      );
                    },
                    child: SessionGlyph(
                      seed: s.iconSeed,
                      state: s.state,
                      size: 30,
                    ),
                  ),
                );
              },
            ),
          ),
          if (state.archivedSessions.isNotEmpty) ...[
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 6),
              child: Divider(height: 1, color: c.border),
            ),
            Tooltip(
              message: 'Archived (${state.archivedSessions.length})',
              child: IconButton(
                onPressed: () {
                  PulsarHaptics.selection();
                  setState(() => _showArchived = true);
                  state.setSidebarCompact(false);
                },
                icon: Icon(Icons.archive_outlined, size: 19, color: c.dim),
              ),
            ),
            const SizedBox(height: 6),
          ],
        ],
      ),
    );
  }

  // MARK: - Expanded Sidebar (Phone + Tablet)

  Widget _buildSidebar(BuildContext context, {required bool isWide}) {
    final c = PulsarColors.of(context);
    final state = widget.appState;
    final multiHost = state.allHostsMode;
    final query = _searchQuery.trim().toLowerCase();
    final filtered = query.isEmpty
        ? state.sessions
        : state.sessions.where((s) {
            return s.displayTitle.toLowerCase().contains(query) ||
                s.name.toLowerCase().contains(query) ||
                s.projectName.toLowerCase().contains(query) ||
                (s.agent?.toLowerCase().contains(query) ?? false) ||
                (s.hostLabel?.toLowerCase().contains(query) ?? false);
          }).toList();

    final grouped = <String, List<PulsarSession>>{};
    final groupTitles = <String, String>{};
    for (final s in filtered) {
      final key = _groupKeyFor(s, multiHost: multiHost);
      grouped.putIfAbsent(key, () => []).add(s);
      groupTitles.putIfAbsent(key, () => _groupTitleFor(s, multiHost: multiHost));
    }
    final sortedGroups = grouped.keys.toList()
      ..sort((a, b) {
        final aw = grouped[a]!.any((s) => s.state == SessionState.waiting);
        final bw = grouped[b]!.any((s) => s.state == SessionState.waiting);
        if (aw != bw) return aw ? -1 : 1;
        return groupTitles[a]!
            .toLowerCase()
            .compareTo(groupTitles[b]!.toLowerCase());
      });

    return SafeArea(
      key: isWide ? const ValueKey('pulsar-full-sidebar') : null,
      child: Column(
        children: [
          // Top Header
          Padding(
            padding: EdgeInsets.fromLTRB(isWide ? 8 : 16, 10, 8, 6),
            child: Row(
              children: [
                if (isWide) ...[
                  Tooltip(
                    message: 'Collapse sidebar',
                    child: IconButton(
                      key: const ValueKey('sidebar-collapse-toggle'),
                      visualDensity: VisualDensity.compact,
                      style: const ButtonStyle(
                        tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                      ),
                      constraints: const BoxConstraints(
                        minWidth: 32,
                        minHeight: 36,
                      ),
                      padding: EdgeInsets.zero,
                      onPressed: () {
                        PulsarHaptics.selection();
                        state.setSidebarCompact(true);
                      },
                      icon: Icon(
                        Icons.view_sidebar_outlined,
                        size: 19,
                        color: c.dim,
                      ),
                    ),
                  ),
                  const SizedBox(width: 4),
                ] else ...[
                  SvgPicture.asset(
                    'assets/images/AgentsGlyph.svg',
                    width: 33,
                    height: 22,
                  ),
                  const SizedBox(width: 10),
                ],
                Expanded(
                  child: Text(
                    'Pulsar Agents',
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: PulsarFonts.displayStyle(
                      size: isWide ? 17 : 22,
                      weight: FontWeight.w700,
                      color: c.star,
                    ),
                  ),
                ),
                PopupMenuButton<ThemeMode>(
                  tooltip: 'Appearance',
                  padding: EdgeInsets.zero,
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
                  child: SizedBox(
                    width: isWide ? 32 : 34,
                    height: 36,
                    child: Center(
                      child: Icon(
                        switch (state.themeMode) {
                          ThemeMode.dark => Icons.dark_mode_outlined,
                          ThemeMode.light => Icons.light_mode_outlined,
                          ThemeMode.system => Icons.contrast,
                        },
                        size: isWide ? 19 : 21,
                        color: c.dim,
                      ),
                    ),
                  ),
                ),
                PopupMenuButton<String>(
                  key: const ValueKey('sidebar-options-menu'),
                  tooltip: isWide ? 'Sidebar options' : 'Options',
                  padding: EdgeInsets.zero,
                  onSelected: (choice) {
                    PulsarHaptics.selection();
                    switch (choice) {
                      case 'collapse_all':
                        state.setAllProjectsCollapsed(true, sortedGroups);
                      case 'expand_all':
                        state.setAllProjectsCollapsed(false, sortedGroups);
                      case 'pair':
                        _openHostEditor();
                      case 'demo_mode':
                        state.setDemoMode(!state.demoModeEnabled);
                    }
                  },
                  itemBuilder: (_) => [
                    if (isWide && sortedGroups.isNotEmpty) ...[
                      const PopupMenuItem(
                        value: 'collapse_all',
                        child: Text('Collapse all projects'),
                      ),
                      const PopupMenuItem(
                        value: 'expand_all',
                        child: Text('Expand all projects'),
                      ),
                      const PopupMenuDivider(),
                    ],
                    const PopupMenuItem(
                      value: 'pair',
                      child: Text('Pair a Pulsar machine'),
                    ),
                    const PopupMenuDivider(),
                    CheckedPopupMenuItem(
                      value: 'demo_mode',
                      checked: state.demoModeEnabled,
                      child: const Text('Demo mode'),
                    ),
                  ],
                  child: SizedBox(
                    width: isWide ? 32 : 34,
                    height: 36,
                    child: Center(
                      child: Icon(
                        Icons.more_horiz,
                        size: isWide ? 19 : 21,
                        color: c.dim,
                      ),
                    ),
                  ),
                ),
                IconButton(
                  key: const ValueKey('sidebar-new-session-button'),
                  tooltip: 'New session',
                  visualDensity: VisualDensity.compact,
                  style: const ButtonStyle(
                    tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                  ),
                  constraints: BoxConstraints(
                    minWidth: isWide ? 32 : 36,
                    minHeight: 36,
                  ),
                  padding: EdgeInsets.zero,
                  onPressed: state.selectedHost == null ? null : _openNewSession,
                  icon: Icon(
                    isWide ? Icons.add : Icons.add_comment_outlined,
                    size: 21,
                    color: state.selectedHost == null ? c.muted : c.accent,
                  ),
                ),
              ],
            ),
          ),

          if (state.hosts.isEmpty) ...[
            Expanded(
              child: isWide
                  ? Padding(
                      padding: const EdgeInsets.fromLTRB(18, 20, 18, 24),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            'No machines paired',
                            style: PulsarFonts.displayStyle(
                              size: 15,
                              color: c.star,
                            ),
                          ),
                          const SizedBox(height: 6),
                          Text(
                            'Pair a machine to follow its agent sessions, diffs, and Inbox.',
                            style: TextStyle(
                              fontSize: 13,
                              color: c.dim,
                              height: 1.4,
                            ),
                          ),
                        ],
                      ),
                    )
                  : _buildOnboardingHero(c),
            ),
          ] else ...[
            // Machine Strip (with unified All machines chip when >= 2 hosts)
            _MachineStrip(
              hosts: state.hosts,
              selectedId: state.selectedHostId,
              allHostsMode: state.allHostsMode,
              stateFor: state.connectionStateFor,
              onSelectAll: () {
                PulsarHaptics.selection();
                state.selectAllHosts();
              },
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
                focusNode: _searchFocus,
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
                          border: Border.all(
                            color: c.red.withValues(alpha: 0.45),
                          ),
                        ),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Row(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Icon(
                                  Icons.warning_amber_rounded,
                                  size: 19,
                                  color: c.red,
                                ),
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
                    if (state.selectedHost != null || state.allHostsMode) ...[
                      _GlobalInboxTile(
                        waitingCount: state.waitingMessages.length,
                        totalCount: state.messages.length,
                        selected: isWide && state.destination is InboxDestination,
                        onTap: () {
                          PulsarHaptics.selection();
                          _openDestination(
                            const InboxDestination(),
                            isWide: isWide,
                          );
                        },
                      ),
                      const SizedBox(height: 14),
                    ],

                    // Empty state
                    if (filtered.isEmpty &&
                        !state.isLoading &&
                        state.errorMessage == null)
                      Padding(
                        padding: const EdgeInsets.symmetric(
                          vertical: 20,
                          horizontal: 6,
                        ),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(
                              query.isEmpty
                                  ? 'No active sessions'
                                  : 'No sessions match "$query"',
                              style: PulsarFonts.displayStyle(
                                size: 16,
                                color: c.star,
                              ),
                            ),
                            const SizedBox(height: 4),
                            Text(
                              query.isEmpty
                                  ? 'Start a session here or on this machine to follow its terminal and changes.'
                                  : 'Try a different session name, project, or agent.',
                              style: TextStyle(
                                fontSize: 13,
                                color: c.dim,
                                height: 1.4,
                              ),
                            ),
                          ],
                        ),
                      ),

                    // Collapsible project sections
                    for (final groupKey in sortedGroups) ...[
                      _ProjectGroupHeader(
                        key: ValueKey('project-group-$groupKey'),
                        title: groupTitles[groupKey]!,
                        count: grouped[groupKey]!.length,
                        waitingCount: grouped[groupKey]!
                            .where((s) => s.state == SessionState.waiting)
                            .length,
                        collapsed:
                            query.isEmpty && state.isProjectCollapsed(groupKey),
                        isRemoteGroup: multiHost,
                        onToggle: () {
                          PulsarHaptics.selection();
                          state.toggleProjectCollapsed(groupKey);
                        },
                      ),
                      if (query.isNotEmpty || !state.isProjectCollapsed(groupKey))
                        for (final session in grouped[groupKey]!) ...[
                          _SessionCard(
                            session: session,
                            selected: isWide && _isSessionSelected(session, state),
                            onTap: () {
                              PulsarHaptics.selection();
                              _openDestination(
                                SessionDestination(
                                  session.name,
                                  hostId: session.hostId,
                                ),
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
                      const SizedBox(height: 6),
                    ],

                    // Archived disclosure
                    if (state.archivedSessions.isNotEmpty && query.isEmpty) ...[
                      InkWell(
                        borderRadius: BorderRadius.circular(12),
                        onTap: () =>
                            setState(() => _showArchived = !_showArchived),
                        child: ConstrainedBox(
                          constraints: const BoxConstraints(minHeight: 44),
                          child: Padding(
                            padding: const EdgeInsets.symmetric(
                              horizontal: 6,
                              vertical: 8,
                            ),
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
                                Icon(
                                  Icons.archive_outlined,
                                  size: 17,
                                  color: c.dim,
                                ),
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
                            selected: isWide && _isSessionSelected(s, state),
                            onTap: () => _openDestination(
                              SessionDestination(s.name, hostId: s.hostId),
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
        ],
      ),
    );
  }
}

// MARK: - Compact Sidebar Rail Button

class _CompactRailButton extends StatelessWidget {
  final String tooltip;
  final bool selected;
  final bool badgeDot;
  final Color? badgeColor;
  final VoidCallback? onTap;
  final Widget child;

  const _CompactRailButton({
    required this.tooltip,
    required this.selected,
    this.badgeDot = false,
    this.badgeColor,
    required this.onTap,
    required this.child,
  });

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    return Semantics(
      button: true,
      selected: selected,
      label: tooltip,
      child: Tooltip(
        message: tooltip,
        child: Material(
          color: Colors.transparent,
          child: InkWell(
            borderRadius: BorderRadius.circular(14),
            onTap: onTap,
            child: Container(
              width: 44,
              height: 44,
              decoration: BoxDecoration(
                color: selected ? c.accentSoft : Colors.transparent,
                borderRadius: BorderRadius.circular(14),
                border: Border.all(
                  color: selected ? c.accent : Colors.transparent,
                  width: 1.3,
                ),
              ),
              child: Stack(
                alignment: Alignment.center,
                children: [
                  child,
                  if (badgeDot)
                    Positioned(
                      top: 5,
                      right: 5,
                      child: Container(
                        width: 7,
                        height: 7,
                        decoration: BoxDecoration(
                          color: badgeColor ?? c.accent,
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

// MARK: - Collapsible Project Group Header

class _ProjectGroupHeader extends StatelessWidget {
  final String title;
  final int count;
  final int waitingCount;
  final bool collapsed;
  final bool isRemoteGroup;
  final VoidCallback onToggle;

  const _ProjectGroupHeader({
    super.key,
    required this.title,
    required this.count,
    required this.waitingCount,
    required this.collapsed,
    required this.isRemoteGroup,
    required this.onToggle,
  });

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    return Semantics(
      button: true,
      label: '$title, $count sessions${collapsed ? ', collapsed' : ''}',
      child: Material(
        color: Colors.transparent,
        child: InkWell(
          borderRadius: BorderRadius.circular(10),
          onTap: onToggle,
          child: Padding(
            padding: const EdgeInsets.fromLTRB(6, 5, 4, 7),
            child: Row(
              children: [
                Icon(
                  isRemoteGroup
                      ? Icons.computer_outlined
                      : Icons.folder_outlined,
                  size: 14,
                  color: c.dim,
                ),
                const SizedBox(width: 6),
                Expanded(
                  child: Text(
                    title,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: PulsarFonts.monoStyle(
                      size: 12,
                      weight: FontWeight.w700,
                      color: c.peri,
                    ),
                  ),
                ),
                if (collapsed && waitingCount > 0) ...[
                  Container(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 6,
                      vertical: 1,
                    ),
                    decoration: BoxDecoration(
                      color: c.accentSoft,
                      borderRadius: BorderRadius.circular(999),
                    ),
                    child: Text(
                      '$waitingCount waiting',
                      style: PulsarFonts.monoStyle(
                        size: 10,
                        weight: FontWeight.w700,
                        color: c.accent,
                      ),
                    ),
                  ),
                  const SizedBox(width: 6),
                ],
                Text(
                  '$count',
                  style: PulsarFonts.monoStyle(
                    size: 11,
                    weight: FontWeight.w600,
                    color: c.dim,
                  ),
                ),
                const SizedBox(width: 2),
                Icon(
                  collapsed
                      ? Icons.keyboard_arrow_right
                      : Icons.keyboard_arrow_down,
                  size: 16,
                  color: c.muted,
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

// MARK: - Machine Strip

class _MachineStrip extends StatelessWidget {
  final List<HostConfig> hosts;
  final String? selectedId;
  final bool allHostsMode;
  final HostConnectionState Function(HostConfig) stateFor;
  final VoidCallback onSelectAll;
  final ValueChanged<String> onSelect;
  final ValueChanged<HostConfig> onEdit;
  final ValueChanged<HostConfig> onDelete;
  final VoidCallback onAdd;

  const _MachineStrip({
    required this.hosts,
    required this.selectedId,
    required this.allHostsMode,
    required this.stateFor,
    required this.onSelectAll,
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
          if (hosts.length > 1) ...[
            _allMachinesChip(context),
            const SizedBox(width: 8),
          ],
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
                  padding: const EdgeInsets.symmetric(
                    horizontal: 15,
                    vertical: 10,
                  ),
                  decoration: BoxDecoration(
                    color: c.card,
                    borderRadius: BorderRadius.circular(999),
                    border: Border.all(
                      color: c.accent.withValues(alpha: 0.55),
                    ),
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

  Widget _allMachinesChip(BuildContext context) {
    final c = PulsarColors.of(context);
    return Semantics(
      button: true,
      selected: allHostsMode,
      label: 'All machines (${hosts.length})',
      child: Material(
        color: Colors.transparent,
        child: InkWell(
          key: const ValueKey('host-chip-all'),
          borderRadius: BorderRadius.circular(999),
          onTap: onSelectAll,
          child: Container(
            constraints: const BoxConstraints(minHeight: 46),
            padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
            decoration: BoxDecoration(
              color: allHostsMode ? c.accentSoft : c.card,
              borderRadius: BorderRadius.circular(999),
              border: Border.all(
                color: allHostsMode ? c.accent : c.border,
                width: allHostsMode ? 1.4 : 1,
              ),
            ),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                Icon(
                  Icons.hub_outlined,
                  size: 16,
                  color: allHostsMode ? c.accent : c.dim,
                ),
                const SizedBox(width: 8),
                Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(
                      'All machines',
                      style: TextStyle(
                        fontSize: 13,
                        fontWeight: FontWeight.w600,
                        color: allHostsMode ? c.star : c.dim,
                      ),
                    ),
                    Text(
                      '${hosts.length} paired',
                      style: PulsarFonts.monoStyle(
                        size: 11,
                        color: allHostsMode ? c.dim : c.muted,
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

  Widget _chip(BuildContext context, HostConfig host) {
    final c = PulsarColors.of(context);
    final selected = !allHostsMode && host.id == selectedId;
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
          onLongPress: () => _showHostMenu(context, host),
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
                      host.isDemo
                          ? 'sample data'
                          : '${host.username}@${host.hostname}',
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
            if (host.isDemo)
              ListTile(
                leading: const Icon(Icons.visibility_off_outlined),
                title: const Text('Turn off demo mode'),
                onTap: () {
                  Navigator.pop(ctx);
                  onDelete(host);
                },
              )
            else ...[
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
                title: Text(
                  'Remove ${host.label}',
                  style: TextStyle(color: c.red),
                ),
                onTap: () {
                  Navigator.pop(ctx);
                  onDelete(host);
                },
              ),
            ],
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
                  padding:
                      const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
                  decoration: BoxDecoration(
                    color: c.accentSoft,
                    borderRadius: BorderRadius.circular(999),
                    border: Border.all(
                      color: c.accent.withValues(alpha: 0.65),
                    ),
                  ),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Container(
                        width: 8,
                        height: 8,
                        decoration: BoxDecoration(
                          color: c.accent,
                          shape: BoxShape.circle,
                        ),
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
                  padding:
                      const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
                  decoration: BoxDecoration(
                    color: c.card,
                    borderRadius: BorderRadius.circular(999),
                    border: Border.all(
                      color: c.violet.withValues(alpha: 0.6),
                    ),
                  ),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Icon(Icons.inbox_rounded, size: 15, color: c.violet),
                      const SizedBox(width: 6),
                      Text(
                        messageCount == 1
                            ? '1 message'
                            : '$messageCount messages',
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
                    waitingCount > 0
                        ? Icons.inbox_rounded
                        : Icons.inbox_outlined,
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
                          fontWeight: waitingCount > 0
                              ? FontWeight.w600
                              : FontWeight.w400,
                          color: waitingCount > 0 ? c.accent : c.dim,
                        ),
                      ),
                    ],
                  ),
                ),
                if (waitingCount > 0)
                  Container(
                    padding:
                        const EdgeInsets.symmetric(horizontal: 9, vertical: 3),
                    decoration: BoxDecoration(
                      color: c.accentSoft,
                      borderRadius: BorderRadius.circular(999),
                      border: Border.all(
                        color: c.accent.withValues(alpha: 0.45),
                      ),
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
      label:
          '${session.displayTitle}, ${session.agent ?? 'agent'}, ${session.statusPhrase}',
      child: GestureDetector(
        onSecondaryTapDown: (details) =>
            _showContextMenu(context, details.globalPosition),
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
                        Wrap(
                          spacing: 6,
                          runSpacing: 4,
                          crossAxisAlignment: WrapCrossAlignment.center,
                          children: [
                            Text(
                              session.displayTitle,
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: PulsarFonts.displayStyle(
                                size: 15,
                                color: isEnded ? c.dim : c.star,
                              ),
                            ),
                            if (isWaiting)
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
                              Icon(
                                Icons.account_tree_outlined,
                                size: 13,
                                color: c.dim,
                              ),
                              const SizedBox(width: 5),
                            ],
                            if (session.isSandboxed) ...[
                              Icon(
                                Icons.shield_outlined,
                                size: 13,
                                color: c.dim,
                              ),
                              const SizedBox(width: 5),
                            ],
                            if (session.usage?.contextPercent != null) ...[
                              ContextMeterBar(
                                percent: session.usage!.contextPercent!,
                              ),
                              const SizedBox(width: 6),
                            ],
                            if (session.lastActiveDate != null)
                              Flexible(
                                child: Text(
                                  formatRelativeTime(session.lastActiveDate!),
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                  style: TextStyle(
                                    fontSize: 11,
                                    color: c.muted,
                                  ),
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
                          padding: const EdgeInsets.symmetric(
                            horizontal: 7,
                            vertical: 2,
                          ),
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
                          decoration: BoxDecoration(
                            color: c.accent,
                            shape: BoxShape.circle,
                          ),
                        )
                      else if (session.state == SessionState.running)
                        Container(
                          width: 8,
                          height: 8,
                          decoration: BoxDecoration(
                            color: c.green,
                            shape: BoxShape.circle,
                          ),
                        ),
                    ],
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }

  Future<void> _showContextMenu(BuildContext context, Offset globalPos) async {
    final c = PulsarColors.of(context);
    final overlay =
        Overlay.of(context).context.findRenderObject() as RenderBox?;
    if (overlay == null) {
      _showActions(context);
      return;
    }
    final choice = await showMenu<String>(
      context: context,
      position: RelativeRect.fromRect(
        Rect.fromLTWH(globalPos.dx, globalPos.dy, 1, 1),
        Offset.zero & overlay.size,
      ),
      items: [
        const PopupMenuItem(value: 'rename', child: Text('Rename session')),
        if (onStop != null)
          PopupMenuItem(
            value: 'stop',
            child: Text('Stop session', style: TextStyle(color: c.red)),
          ),
        if (onArchive != null)
          const PopupMenuItem(value: 'archive', child: Text('Archive session')),
        if (onUnarchive != null)
          const PopupMenuItem(value: 'unarchive', child: Text('Restore')),
      ],
    );
    switch (choice) {
      case 'rename':
        onRename();
      case 'stop':
        onStop?.call();
      case 'archive':
        onArchive?.call();
      case 'unarchive':
        onUnarchive?.call();
    }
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
                title: const Text('Restore'),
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
