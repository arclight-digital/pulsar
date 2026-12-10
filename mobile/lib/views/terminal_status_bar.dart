import 'package:flutter/material.dart';
import '../models/pulsar_models.dart';
import '../theme/pulsar_theme.dart';
import '../theme/session_glyph.dart';
import 'terminal_view.dart';

/// Pulsar's compact, mobile-first status strip beneath the terminal, replacing
/// tmux's hidden status bar (`PULSAR_AGENT_VIEW=1`).
///
/// Designed for narrow phone viewports with zero horizontal scrolling and zero
/// duplication of the top AppBar or tab badges:
/// - **Left:** live state dot + short status (or `Attaching` / tappable orange
///   `Reconnect`), followed by the short model/agent name.
/// - **Right:** compact context gauge + percentage (color-coded at 75%/90%),
///   quiet icon-only flags when relevant (sandbox shield, orange warning shield
///   for permissive "Never asks" mode, worktree branch), and a subtle expand
///   chevron.
/// - **Tap anywhere on the bar:** opens the full Session Details sheet with
///   exact token counts, permission mode, sandbox, folder, branch, machine, and
///   quick actions.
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

  const TerminalStatusBar({
    super.key,
    required this.host,
    required this.session,
    required this.connectionStatus,
    required this.unreadMessages,
    required this.onReconnect,
    this.onOpenChanges,
    this.onOpenInbox,
  });

  // Lifted slightly above `#0B0E1A` terminal ink (desktop's `mix(bg, fg, 0.065)`)
  // and cleanly distinct from `#0F1222` accessory bar below.
  static const _barBackground = Color(0xFF13172B);

  @override
  Widget build(BuildContext context) {
    const c = PulsarColors.dark;
    final modelOrAgent =
        session.usage?.shortModelName ?? session.agent ?? 'Shell';
    final contextText = session.usage?.formattedContext;
    final contextPct = session.usage?.contextPercent;
    final modeInfo = session.usage?.modeInfo;

    return Theme(
      data: PulsarTheme.build(Brightness.dark),
      child: Material(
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
                      Padding(
                        padding: const EdgeInsets.symmetric(horizontal: 6),
                        child: Text(
                          '·',
                          style: TextStyle(
                            fontSize: 12,
                            fontWeight: FontWeight.w700,
                            color: c.muted,
                          ),
                        ),
                      ),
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
      ),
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

  void _showDetailsSheet(BuildContext context) {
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

class _SessionDetailsSheet extends StatelessWidget {
  final HostConfig host;
  final PulsarSession session;
  final TerminalConnectionStatus connectionStatus;
  final int unreadMessages;
  final VoidCallback onReconnect;
  final VoidCallback? onOpenChanges;
  final VoidCallback? onOpenInbox;

  const _SessionDetailsSheet({
    required this.host,
    required this.session,
    required this.connectionStatus,
    required this.unreadMessages,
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
                    session.isSandboxed ? 'Sandboxed' : 'Host',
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
                  label: Text(
                    connectionStatus == TerminalConnectionStatus.disconnected
                        ? 'Reconnect'
                        : 'Reattach',
                  ),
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
