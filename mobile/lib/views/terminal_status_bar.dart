import 'package:material_ui/material_ui.dart';
import '../models/pulsar_models.dart';
import '../theme/pulsar_theme.dart';
import '../theme/session_glyph.dart';
import 'terminal_view.dart';

/// Pulsar's status strip beneath the terminal, replacing tmux's hidden status
/// bar (`PULSAR_AGENT_VIEW=1`).
///
/// - **Phone / narrow widths (`< 560dp` effective or `!tabletMode`):** compact,
///   non-scrolling mobile bar showing live state, short model/agent name,
///   context gauge + percentage, quiet flag icons, and a tap target for the
///   full Session Details sheet.
/// - **Tablet wide mode (`tabletMode && effectiveWidth >= 560dp`):** desktop
///   Pulsar Agents single-row status strip showing live state + elapsed time,
///   model/agent, permission mode, sandbox/worktree flags, full token context
///   meter (`84k / 200k · 42%`), and direct Shell / Changes / Inbox toggle
///   pills.
///
/// Always renders in Pulsar Dark tokens between the dark terminal canvas and
/// `TerminalAccessoryBar`. State is shown only via dots, text color, and fills
/// — never edge bars.
class TerminalStatusBar extends StatelessWidget {
  final HostConfig host;
  final PulsarSession session;
  final TerminalConnectionStatus connectionStatus;
  final int unreadMessages;
  final VoidCallback onReconnect;
  final VoidCallback? onOpenChanges;
  final VoidCallback? onOpenInbox;
  final VoidCallback? onToggleShell;
  final bool shellOpen;
  final bool railOpen;
  final int railTab;
  final bool tabletMode;

  const TerminalStatusBar({
    super.key,
    required this.host,
    required this.session,
    required this.connectionStatus,
    required this.unreadMessages,
    required this.onReconnect,
    this.onOpenChanges,
    this.onOpenInbox,
    this.onToggleShell,
    this.shellOpen = false,
    this.railOpen = false,
    this.railTab = 0,
    this.tabletMode = false,
  });

  // Lifted slightly above `#0B0E1A` terminal ink (desktop's `mix(bg, fg, 0.065)`)
  // and cleanly distinct from `#0F1222` accessory bar below.
  static const _barBackground = Color(0xFF13172B);

  @override
  Widget build(BuildContext context) {
    return Theme(
      data: PulsarTheme.build(Brightness.dark),
      child: LayoutBuilder(
        builder: (context, constraints) {
          final textScale =
              MediaQuery.textScalerOf(context).scale(1.0).clamp(1.0, 2.5);
          final effectiveWidth = constraints.maxWidth / textScale;
          if (tabletMode && effectiveWidth >= 660) {
            return _buildWideBar(context, effectiveWidth);
          }
          return _buildCompactBar(context);
        },
      ),
    );
  }

  Widget _buildCompactBar(BuildContext context) {
    const c = PulsarColors.dark;
    final modelOrAgent =
        session.usage?.shortModelName ?? session.agent ?? 'Shell';
    final contextText = session.usage?.formattedContext;
    final contextPct = session.usage?.contextPercent;
    final modeInfo = session.usage?.modeInfo;

    return Material(
      color: _barBackground,
      child: InkWell(
        key: const ValueKey('pulsar-terminal-status-bar'),
        onTap: () {
          PulsarHaptics.selection();
          _showDetailsSheet(context);
        },
        child: Container(
          width: double.infinity,
          constraints: const BoxConstraints(minHeight: 30),
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
          decoration: BoxDecoration(
            border: Border(
              top: BorderSide(color: c.border, width: 1),
            ),
          ),
          child: Row(
            children: [
              // Leading cluster: live state + short model/agent name
              Expanded(
                child: Row(
                  children: [
                    _buildStateLead(c),
                    _dotSeparator(c),
                    Flexible(
                      child: Text(
                        modelOrAgent,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(
                          fontFamily: PulsarFonts.display,
                          fontSize: 11.5,
                          fontWeight: FontWeight.w600,
                          color: c.star,
                        ),
                      ),
                    ),
                  ],
                ),
              ),

              const SizedBox(width: 8),

              // Trailing cluster: compact context meter + quiet status icons + expand cue
              Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  if (contextPct != null) ...[
                    _buildCompactContext(c, contextPct),
                    const SizedBox(width: 8),
                  ] else if (contextText != null) ...[
                    Text(
                      contextText,
                      style: PulsarFonts.monoStyle(
                        size: 11,
                        weight: FontWeight.w500,
                        color: c.dim,
                      ).copyWith(
                        fontFeatures: const [FontFeature.tabularFigures()],
                      ),
                    ),
                    const SizedBox(width: 8),
                  ],
                  if (modeInfo?.warn == true) ...[
                    Tooltip(
                      message: 'Permission mode: ${modeInfo!.label}',
                      child: Icon(
                        Icons.gpp_maybe_outlined,
                        size: 13,
                        color: c.orange,
                      ),
                    ),
                    const SizedBox(width: 6),
                  ],
                  if (session.isSandboxed) ...[
                    Tooltip(
                      message: 'Sandboxed',
                      child: Icon(
                        Icons.shield_outlined,
                        size: 13,
                        color: c.dim,
                      ),
                    ),
                    const SizedBox(width: 6),
                  ],
                  if (session.isWorktree) ...[
                    Tooltip(
                      message: 'Worktree branch: ${session.name}',
                      child: Icon(
                        Icons.call_split,
                        size: 13,
                        color: c.dim,
                      ),
                    ),
                    const SizedBox(width: 6),
                  ],
                  Icon(
                    Icons.keyboard_arrow_up_rounded,
                    size: 15,
                    color: c.muted,
                  ),
                ],
              ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildWideBar(BuildContext context, double effectiveWidth) {
    const c = PulsarColors.dark;
    final usage = session.usage;
    final modelOrAgent = usage?.shortModelName ?? session.agent ?? 'Shell';
    final ctxTokens = usage?.formattedContext;
    final ctxWindow = usage?.formattedContextWindow;
    final ctxPct = usage?.contextPercent;
    final modeInfo = usage?.modeInfo;
    final elapsed = session.state != SessionState.ended
        ? formatElapsedSince(session.started)
        : null;

    final showElapsed = effectiveWidth >= 740;
    final showVerboseContext = effectiveWidth >= 780;
    final showToggleLabels = effectiveWidth >= 900;
    final showPermissionText = effectiveWidth >= 960;
    final showSandboxChip = effectiveWidth >= 1080 && session.isSandboxed;
    final showWorktreeChip = effectiveWidth >= 1180 && session.isWorktree;

    return Material(
      color: _barBackground,
      child: Container(
        key: const ValueKey('pulsar-terminal-status-bar'),
        width: double.infinity,
        constraints: const BoxConstraints(minHeight: 32),
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
        decoration: BoxDecoration(
          border: Border(
            top: BorderSide(color: c.border, width: 1),
          ),
        ),
        child: Row(
          children: [
            // Leading telemetry cluster — tap opens full Session Details dialog
            Expanded(
              child: InkWell(
                borderRadius: BorderRadius.circular(8),
                onTap: () {
                  PulsarHaptics.selection();
                  _showDetailsSheet(context);
                },
                child: Padding(
                  padding: const EdgeInsets.symmetric(vertical: 2),
                  child: Row(
                    children: [
                      Flexible(
                        flex: 0,
                        child: _buildStateLead(c),
                      ),
                      if (showElapsed &&
                          elapsed != null &&
                          connectionStatus ==
                              TerminalConnectionStatus.connected) ...[
                        _dotSeparator(c),
                        Text(
                          elapsed,
                          style: PulsarFonts.monoStyle(
                            size: 11,
                            color: c.dim,
                          ).copyWith(
                            fontFeatures: const [FontFeature.tabularFigures()],
                          ),
                        ),
                      ],
                      _dotSeparator(c),
                      Flexible(
                        child: Text(
                          modelOrAgent,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(
                            fontFamily: PulsarFonts.display,
                            fontSize: 11.5,
                            fontWeight: FontWeight.w600,
                            color: c.star,
                          ),
                        ),
                      ),
                      if (modeInfo != null && showPermissionText) ...[
                        _dotSeparator(c),
                        if (modeInfo.warn) ...[
                          Icon(
                            Icons.gpp_maybe_outlined,
                            size: 13,
                            color: c.orange,
                          ),
                          const SizedBox(width: 4),
                        ],
                        Flexible(
                          child: Text(
                            modeInfo.label,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: TextStyle(
                              fontSize: 11,
                              fontWeight: modeInfo.warn
                                  ? FontWeight.w600
                                  : FontWeight.w400,
                              color: modeInfo.warn ? c.orange : c.dim,
                            ),
                          ),
                        ),
                      ] else if (modeInfo?.warn == true) ...[
                        const SizedBox(width: 6),
                        Tooltip(
                          message: 'Permission mode: ${modeInfo!.label}',
                          child: Icon(
                            Icons.gpp_maybe_outlined,
                            size: 13,
                            color: c.orange,
                          ),
                        ),
                      ],
                      if (showSandboxChip) ...[
                        const SizedBox(width: 8),
                        _metaFlag(c, Icons.shield_outlined, 'Sandbox'),
                      ] else if (session.isSandboxed) ...[
                        const SizedBox(width: 6),
                        Tooltip(
                          message: 'Sandboxed',
                          child: Icon(
                            Icons.shield_outlined,
                            size: 13,
                            color: c.dim,
                          ),
                        ),
                      ],
                      if (showWorktreeChip) ...[
                        const SizedBox(width: 8),
                        _metaFlag(c, Icons.call_split, session.name),
                      ] else if (session.isWorktree) ...[
                        const SizedBox(width: 6),
                        Tooltip(
                          message: 'Worktree branch: ${session.name}',
                          child: Icon(
                            Icons.call_split,
                            size: 13,
                            color: c.dim,
                          ),
                        ),
                      ],
                    ],
                  ),
                ),
              ),
            ),

            const SizedBox(width: 8),

            // Trailing context meter + interactive Shell / Changes / Inbox toggles
            Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                if (ctxPct != null) ...[
                  _buildWideContext(
                    c,
                    percent: ctxPct,
                    tokens: showVerboseContext ? ctxTokens : null,
                    window: showVerboseContext ? ctxWindow : null,
                  ),
                  const SizedBox(width: 8),
                ] else if (ctxTokens != null) ...[
                  Text(
                    ctxTokens,
                    style: PulsarFonts.monoStyle(
                      size: 11,
                      weight: FontWeight.w500,
                      color: c.dim,
                    ).copyWith(
                      fontFeatures: const [FontFeature.tabularFigures()],
                    ),
                  ),
                  const SizedBox(width: 8),
                ],
                if (onToggleShell != null ||
                    onOpenChanges != null ||
                    onOpenInbox != null)
                  Container(
                    width: 1,
                    height: 14,
                    margin: const EdgeInsets.only(right: 6),
                    color: c.border,
                  ),
                if (onToggleShell != null) ...[
                  _StatusToggleChip(
                    key: const ValueKey('status-bar-shell-toggle'),
                    icon: Icons.terminal,
                    label: 'Shell',
                    showLabel: showToggleLabels,
                    active: shellOpen,
                    onTap: onToggleShell!,
                  ),
                  const SizedBox(width: 4),
                ],
                if (onOpenChanges != null) ...[
                  _StatusToggleChip(
                    key: const ValueKey('status-bar-changes-toggle'),
                    icon: Icons.difference_outlined,
                    label: session.snapshots > 0
                        ? 'Changes (${session.snapshots})'
                        : 'Changes',
                    showLabel: showToggleLabels,
                    active: railOpen && railTab == 0,
                    onTap: onOpenChanges!,
                  ),
                  const SizedBox(width: 4),
                ],
                if (onOpenInbox != null) ...[
                  _StatusToggleChip(
                    key: const ValueKey('status-bar-inbox-toggle'),
                    icon: Icons.inbox_outlined,
                    label: unreadMessages > 0
                        ? 'Inbox ($unreadMessages)'
                        : 'Inbox',
                    showLabel: showToggleLabels,
                    active: railOpen && railTab == 1,
                    highlight: unreadMessages > 0,
                    onTap: onOpenInbox!,
                  ),
                  const SizedBox(width: 4),
                ],
                Tooltip(
                  message: 'Session details',
                  child: InkWell(
                    key: const ValueKey('status-bar-details-button'),
                    borderRadius: BorderRadius.circular(6),
                    onTap: () {
                      PulsarHaptics.selection();
                      _showDetailsSheet(context);
                    },
                    child: Padding(
                      padding: const EdgeInsets.all(4),
                      child: Icon(
                        Icons.info_outline,
                        size: 14,
                        color: c.muted,
                      ),
                    ),
                  ),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }

  Widget _dotSeparator(PulsarColors c) {
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 6),
      child: Text(
        '·',
        style: TextStyle(
          fontSize: 12,
          fontWeight: FontWeight.w700,
          color: c.muted,
        ),
      ),
    );
  }

  Widget _metaFlag(PulsarColors c, IconData icon, String label) {
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        Icon(icon, size: 12, color: c.dim),
        const SizedBox(width: 3),
        Text(
          label,
          style: PulsarFonts.monoStyle(size: 10.5, color: c.dim),
        ),
      ],
    );
  }

  Widget _buildStateLead(PulsarColors c) {
    switch (connectionStatus) {
      case TerminalConnectionStatus.connecting:
        return Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            SizedBox(
              width: 10,
              height: 10,
              child: CircularProgressIndicator(
                strokeWidth: 1.6,
                color: c.accent,
              ),
            ),
            const SizedBox(width: 6),
            Text(
              'Attaching',
              style: PulsarFonts.monoStyle(
                size: 11,
                weight: FontWeight.w500,
                color: c.dim,
              ),
            ),
          ],
        );

      case TerminalConnectionStatus.disconnected:
        return Semantics(
          button: true,
          label: 'Disconnected. Tap to reconnect terminal',
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTap: () {
              PulsarHaptics.tap();
              onReconnect();
            },
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
              decoration: BoxDecoration(
                color: c.orangeSoft,
                borderRadius: BorderRadius.circular(7),
                border: Border.all(
                  color: c.orange.withValues(alpha: 0.65),
                  width: 1,
                ),
              ),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Container(
                    width: 6,
                    height: 6,
                    decoration: BoxDecoration(
                      color: c.orange,
                      shape: BoxShape.circle,
                    ),
                  ),
                  const SizedBox(width: 5),
                  Text(
                    'Reconnect',
                    style: PulsarFonts.monoStyle(
                      size: 10.5,
                      weight: FontWeight.w600,
                      color: c.orange,
                    ),
                  ),
                ],
              ),
            ),
          ),
        );

      case TerminalConnectionStatus.connected:
        final isWaiting = session.state == SessionState.waiting;
        final isRunning = session.state == SessionState.running;
        final dotColor = isWaiting
            ? c.accent
            : isRunning
                ? c.accent.withValues(alpha: 0.65)
                : c.muted;

        return Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Container(
              width: 7,
              height: 7,
              decoration: BoxDecoration(
                color: dotColor,
                shape: BoxShape.circle,
                boxShadow: isWaiting
                    ? [
                        BoxShadow(
                          color: c.accent.withValues(alpha: 0.45),
                          blurRadius: 5,
                          spreadRadius: 1,
                        ),
                      ]
                    : null,
              ),
            ),
            const SizedBox(width: 6),
            Text(
              session.statusPhrase,
              style: TextStyle(
                fontFamily: PulsarFonts.display,
                fontSize: 11.5,
                fontWeight: isWaiting ? FontWeight.w700 : FontWeight.w500,
                color: isWaiting
                    ? c.accent
                    : isRunning
                        ? c.star
                        : c.dim,
              ),
            ),
          ],
        );
    }
  }

  Widget _buildCompactContext(PulsarColors c, double percent) {
    final pctColor = percent >= 90
        ? c.red
        : percent >= 75
            ? c.orange
            : c.dim;

    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        ContextMeterBar(percent: percent, width: 28),
        const SizedBox(width: 5),
        Text(
          '${percent.round()}%',
          style: PulsarFonts.monoStyle(
            size: 11,
            weight: FontWeight.w600,
            color: pctColor,
          ).copyWith(fontFeatures: const [FontFeature.tabularFigures()]),
        ),
      ],
    );
  }

  Widget _buildWideContext(
    PulsarColors c, {
    required double percent,
    String? tokens,
    String? window,
  }) {
    final pctColor = percent >= 90
        ? c.red
        : percent >= 75
            ? c.orange
            : c.dim;
    final label = (tokens != null && window != null)
        ? '$tokens / $window · ${percent.round()}%'
        : '${percent.round()}%';

    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        ContextMeterBar(percent: percent, width: 40),
        const SizedBox(width: 6),
        Text(
          label,
          style: PulsarFonts.monoStyle(
            size: 11,
            weight: FontWeight.w600,
            color: pctColor,
          ).copyWith(fontFeatures: const [FontFeature.tabularFigures()]),
        ),
      ],
    );
  }

  void _showDetailsSheet(BuildContext context) {
    if (tabletMode) {
      showDialog<void>(
        context: context,
        builder: (dialogCtx) {
          final c = PulsarColors.of(dialogCtx);
          return Dialog(
            backgroundColor: c.elevated,
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(20),
              side: BorderSide(color: c.border),
            ),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 460, maxHeight: 620),
              child: Padding(
                padding: const EdgeInsets.only(top: 16),
                child: _SessionDetailsSheet(
                  host: host,
                  session: session,
                  connectionStatus: connectionStatus,
                  unreadMessages: unreadMessages,
                  showCloseButton: true,
                  onReconnect: () {
                    Navigator.of(dialogCtx).pop();
                    onReconnect();
                  },
                  onOpenChanges: onOpenChanges == null
                      ? null
                      : () {
                          Navigator.of(dialogCtx).pop();
                          onOpenChanges!();
                        },
                  onOpenInbox: onOpenInbox == null
                      ? null
                      : () {
                          Navigator.of(dialogCtx).pop();
                          onOpenInbox!();
                        },
                ),
              ),
            ),
          );
        },
      );
      return;
    }

    showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      showDragHandle: true,
      builder: (sheetCtx) => _SessionDetailsSheet(
        host: host,
        session: session,
        connectionStatus: connectionStatus,
        unreadMessages: unreadMessages,
        onReconnect: () {
          Navigator.of(sheetCtx).pop();
          onReconnect();
        },
        onOpenChanges: onOpenChanges == null
            ? null
            : () {
                Navigator.of(sheetCtx).pop();
                onOpenChanges!();
              },
        onOpenInbox: onOpenInbox == null
            ? null
            : () {
                Navigator.of(sheetCtx).pop();
                onOpenInbox!();
              },
      ),
    );
  }
}

class _StatusToggleChip extends StatelessWidget {
  final IconData icon;
  final String label;
  final bool showLabel;
  final bool active;
  final bool highlight;
  final VoidCallback onTap;

  const _StatusToggleChip({
    super.key,
    required this.icon,
    required this.label,
    this.showLabel = true,
    required this.active,
    this.highlight = false,
    required this.onTap,
  });

  @override
  Widget build(BuildContext context) {
    const c = PulsarColors.dark;
    final fg = active
        ? c.accent
        : highlight
            ? c.star
            : c.dim;
    return Semantics(
      button: true,
      selected: active,
      label: label,
      child: Tooltip(
        message: label,
        child: Material(
          color: Colors.transparent,
          child: InkWell(
            borderRadius: BorderRadius.circular(7),
            onTap: () {
              PulsarHaptics.selection();
              onTap();
            },
            child: Container(
              padding: EdgeInsets.symmetric(
                horizontal: showLabel ? 7 : 5,
                vertical: 3,
              ),
              decoration: BoxDecoration(
                color: active ? c.accentSoft : Colors.transparent,
                borderRadius: BorderRadius.circular(7),
                border: Border.all(
                  color: active
                      ? c.accent.withValues(alpha: 0.55)
                      : Colors.transparent,
                  width: 1,
                ),
              ),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Icon(icon, size: 12.5, color: fg),
                  if (showLabel) ...[
                    const SizedBox(width: 4),
                    Text(
                      label,
                      style: TextStyle(
                        fontFamily: PulsarFonts.display,
                        fontSize: 11,
                        fontWeight: active || highlight
                            ? FontWeight.w600
                            : FontWeight.w500,
                        color: fg,
                      ),
                    ),
                  ],
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _SessionDetailsSheet extends StatelessWidget {
  final HostConfig host;
  final PulsarSession session;
  final TerminalConnectionStatus connectionStatus;
  final int unreadMessages;
  final bool showCloseButton;
  final VoidCallback onReconnect;
  final VoidCallback? onOpenChanges;
  final VoidCallback? onOpenInbox;

  const _SessionDetailsSheet({
    required this.host,
    required this.session,
    required this.connectionStatus,
    required this.unreadMessages,
    this.showCloseButton = false,
    required this.onReconnect,
    this.onOpenChanges,
    this.onOpenInbox,
  });

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    final usage = session.usage;
    final modeInfo = usage?.modeInfo;
    final ctxTokens = usage?.formattedContext;
    final ctxWindow = usage?.formattedContextWindow;
    final ctxPct = usage?.contextPercent;

    final modelSummary = [
      if (usage?.shortModelName != null) usage!.shortModelName!,
      if (session.agent != null && session.agent != usage?.shortModelName)
        session.agent!,
    ].join(' · ');

    return SafeArea(
      top: false,
      child: SingleChildScrollView(
        padding: const EdgeInsets.fromLTRB(20, 0, 20, 20),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            // Header
            Row(
              children: [
                SessionGlyph(
                  seed: session.iconSeed,
                  state: session.state,
                  size: 34,
                ),
                const SizedBox(width: 10),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        session.displayTitle,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: PulsarFonts.displayStyle(size: 16, color: c.star),
                      ),
                      const SizedBox(height: 2),
                      Text(
                        session.statusPhrase,
                        style: TextStyle(
                          fontSize: 12.5,
                          fontWeight: session.state == SessionState.waiting
                              ? FontWeight.w700
                              : FontWeight.w500,
                          color: session.state == SessionState.waiting
                              ? c.accent
                              : c.dim,
                        ),
                      ),
                    ],
                  ),
                ),
                if (showCloseButton)
                  IconButton(
                    tooltip: 'Close',
                    onPressed: () => Navigator.of(context).pop(),
                    icon: Icon(Icons.close, size: 19, color: c.dim),
                  ),
              ],
            ),

            // Context card (when metered)
            if (ctxTokens != null) ...[
              const SizedBox(height: 16),
              Container(
                padding: const EdgeInsets.all(14),
                decoration: BoxDecoration(
                  color: c.card,
                  borderRadius: BorderRadius.circular(16),
                  border: Border.all(color: c.border),
                ),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Row(
                      mainAxisAlignment: MainAxisAlignment.spaceBetween,
                      children: [
                        Text(
                          'Context',
                          style: TextStyle(
                            fontSize: 12,
                            fontWeight: FontWeight.w600,
                            color: c.dim,
                          ),
                        ),
                        Text(
                          ctxWindow != null && ctxPct != null
                              ? '$ctxTokens / $ctxWindow · ${ctxPct.round()}%'
                              : ctxTokens,
                          style: PulsarFonts.monoStyle(
                            size: 12,
                            weight: FontWeight.w600,
                            color: ctxPct != null && ctxPct >= 90
                                ? c.red
                                : ctxPct != null && ctxPct >= 75
                                    ? c.orange
                                    : c.star,
                          ),
                        ),
                      ],
                    ),
                    if (ctxPct != null) ...[
                      const SizedBox(height: 10),
                      LayoutBuilder(
                        builder: (_, constraints) => ContextMeterBar(
                          percent: ctxPct,
                          width: constraints.maxWidth,
                        ),
                      ),
                    ],
                  ],
                ),
              ),
            ],

            // Full session metadata
            const SizedBox(height: 12),
            Container(
              padding: const EdgeInsets.all(14),
              decoration: BoxDecoration(
                color: c.card,
                borderRadius: BorderRadius.circular(16),
                border: Border.all(color: c.border),
              ),
              child: Column(
                children: [
                  if (modelSummary.isNotEmpty)
                    _detailRow(c, 'Model', modelSummary),
                  if (modeInfo != null)
                    _detailRow(
                      c,
                      'Permissions',
                      modeInfo.label,
                      valueColor: modeInfo.warn ? c.orange : null,
                    ),
                  _detailRow(
                    c,
                    'Sandbox',
                    session.isSandboxed ? 'On' : 'Off',
                  ),
                  if (session.isWorktree)
                    _detailRow(c, 'Branch', session.name, mono: true),
                  if (session.dir != null && session.dir!.isNotEmpty)
                    _detailRow(c, 'Folder', session.dir!, mono: true),
                  if (session.account != null && session.account!.isNotEmpty)
                    _detailRow(c, 'Account', session.account!),
                  _detailRow(
                    c,
                    'Machine',
                    host.isDemo
                        ? host.label
                        : '${host.label} (${host.hostname})',
                  ),
                ],
              ),
            ),

            // Quick jump actions
            const SizedBox(height: 14),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                if (onOpenChanges != null)
                  OutlinedButton.icon(
                    onPressed: onOpenChanges,
                    icon: const Icon(Icons.difference_outlined, size: 17),
                    label: Text(
                      session.snapshots > 0
                          ? 'Changes (${session.snapshots})'
                          : 'Changes',
                    ),
                  ),
                if (onOpenInbox != null)
                  OutlinedButton.icon(
                    onPressed: onOpenInbox,
                    icon: const Icon(Icons.inbox_outlined, size: 17),
                    label: Text(
                      unreadMessages > 0
                          ? 'Inbox ($unreadMessages)'
                          : 'Inbox',
                    ),
                  ),
                OutlinedButton.icon(
                  onPressed: onReconnect,
                  icon: const Icon(Icons.refresh, size: 17),
                  label: const Text('Reconnect'),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }

  Widget _detailRow(
    PulsarColors c,
    String label,
    String value, {
    bool mono = false,
    Color? valueColor,
  }) {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 4),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.baseline,
        textBaseline: TextBaseline.alphabetic,
        children: [
          SizedBox(
            width: 92,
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
            child: Text(
              value,
              style: mono
                  ? PulsarFonts.monoStyle(
                      size: 12,
                      color: valueColor ?? c.star,
                    )
                  : TextStyle(
                      fontSize: 13,
                      fontWeight:
                          valueColor != null ? FontWeight.w600 : FontWeight.w400,
                      color: valueColor ?? c.star,
                    ),
            ),
          ),
        ],
      ),
    );
  }
}
