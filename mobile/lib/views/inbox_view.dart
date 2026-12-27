import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import '../models/pulsar_models.dart';
import '../state/app_state.dart';
import '../theme/pulsar_theme.dart';

class InboxView extends StatefulWidget {
  final AppState appState;
  final HostConfig host;
  final PulsarSession session;
  final VoidCallback? onJumpToTerminal;

  const InboxView({
    super.key,
    required this.appState,
    required this.host,
    required this.session,
    this.onJumpToTerminal,
  });

  @override
  State<InboxView> createState() => _InboxViewState();
}

class _InboxViewState extends State<InboxView> {
  final _draftController = TextEditingController();
  PulsarMessage? _replyingTo;
  bool _sending = false;

  @override
  void dispose() {
    _draftController.dispose();
    super.dispose();
  }

  Future<void> _send() async {
    final text = _draftController.text.trim();
    if (text.isEmpty || _sending) return;
    setState(() => _sending = true);
    try {
      await widget.appState.transportFor(widget.host).sendMessage(
            to: widget.session.name,
            from: 'mobile',
            text: text,
            replyTo: _replyingTo?.id,
          );
      _draftController.clear();
      setState(() => _replyingTo = null);
      PulsarHaptics.heavy();
      await widget.appState.refresh(silent: true);
    } catch (e) {
      if (mounted) {
        widget.appState.showToast(
          'Could not send message: ${AppState.describeError(e)}',
          isError: true,
        );
      }
    } finally {
      if (mounted) setState(() => _sending = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    final items = widget.appState.messages
        .where((m) =>
            (m.to == widget.session.name || m.from == widget.session.name) &&
            (m.hostId == null || m.hostId == widget.host.id))
        .toList()
      ..sort((a, b) => b.at.compareTo(a.at));

    return Column(
      children: [
        Expanded(
          child: items.isEmpty
              ? Center(
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Icon(Icons.inbox_outlined, size: 42, color: c.muted),
                      const SizedBox(height: 10),
                      Text(
                        'No messages',
                        style: PulsarFonts.displayStyle(size: 18, color: c.star),
                      ),
                      const SizedBox(height: 4),
                      Text(
                        'Messages to and from ${widget.session.displayTitle} appear here.',
                        style: TextStyle(fontSize: 13, color: c.dim),
                      ),
                    ],
                  ),
                )
              : RefreshIndicator(
                  color: c.accent,
                  onRefresh: () => widget.appState.refresh(),
                  child: ListView.separated(
                    padding: const EdgeInsets.all(14),
                    itemCount: items.length,
                    separatorBuilder: (_, __) => const SizedBox(height: 10),
                    itemBuilder: (context, index) {
                      final msg = items[index];
                      return InboxMessageCard(
                        message: msg,
                        showRecipient: true,
                        onPaste: (msg.to == widget.session.name && msg.isWaiting)
                            ? () async {
                                if (await widget.appState
                                    .takeAndPasteMessage(msg)) {
                                  widget.onJumpToTerminal?.call();
                                }
                              }
                            : null,
                        onReply: () {
                          PulsarHaptics.selection();
                          setState(() => _replyingTo = msg);
                        },
                        onToggleRead: () => widget.appState.markMessagesRead(
                          [msg.id],
                          read: !msg.read,
                          hostOverride: widget.host,
                        ),
                        onDelete: () => widget.appState.deleteMessages(
                          [msg.id],
                          hostOverride: widget.host,
                        ),
                      );
                    },
                  ),
                ),
        ),
        SafeArea(
          top: false,
          child: Padding(
            padding: const EdgeInsets.fromLTRB(12, 6, 12, 10),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                if (_replyingTo != null) ...[
                  Container(
                    padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 6),
                    decoration: BoxDecoration(
                      color: c.accentSoft,
                      borderRadius: BorderRadius.circular(999),
                      border: Border.all(color: c.accent.withValues(alpha: 0.45)),
                    ),
                    child: Row(
                      children: [
                        Icon(Icons.reply, size: 15, color: c.accent),
                        const SizedBox(width: 6),
                        Expanded(
                          child: Text(
                            'Replying to ${_replyingTo!.senderLabel}',
                            style: TextStyle(
                              fontSize: 12,
                              fontWeight: FontWeight.w600,
                              color: c.star,
                            ),
                          ),
                        ),
                        IconButton(
                          tooltip: 'Cancel reply',
                          icon: Icon(Icons.close, size: 16, color: c.dim),
                          onPressed: () => setState(() => _replyingTo = null),
                        ),
                      ],
                    ),
                  ),
                  const SizedBox(height: 6),
                ],
                Row(
                  crossAxisAlignment: CrossAxisAlignment.end,
                  children: [
                    Expanded(
                      child: TextField(
                        controller: _draftController,
                        minLines: 1,
                        maxLines: 4,
                        onChanged: (_) => setState(() {}),
                        style: TextStyle(fontSize: 14, color: c.star),
                        decoration: InputDecoration(
                          hintText: 'Message ${widget.session.displayTitle}',
                          hintStyle: TextStyle(color: c.muted),
                          isDense: true,
                          constraints: const BoxConstraints(
                            minHeight: PulsarTapArea.size,
                          ),
                          filled: true,
                          fillColor: c.card.withValues(alpha: 0.78),
                          contentPadding: const EdgeInsets.symmetric(
                            horizontal: 16,
                            vertical: 11,
                          ),
                          border: OutlineInputBorder(
                            borderRadius: BorderRadius.circular(22),
                            borderSide: BorderSide.none,
                          ),
                        ),
                      ),
                    ),
                    const SizedBox(width: 8),
                    FilledButton(
                      onPressed:
                          (_draftController.text.trim().isEmpty || _sending)
                              ? null
                              : _send,
                      style: FilledButton.styleFrom(
                        shape: const CircleBorder(),
                        padding: const EdgeInsets.all(11),
                        minimumSize: const Size(42, 42),
                      ),
                      child: const Icon(Icons.arrow_upward, size: 18),
                    ),
                  ],
                ),
              ],
            ),
          ),
        ),
      ],
    );
  }
}

/// Shared message card used in both Global Inbox and per-session Inbox.
class InboxMessageCard extends StatelessWidget {
  final PulsarMessage message;
  final bool showRecipient;
  final VoidCallback? onPaste;
  final VoidCallback? onReply;
  final VoidCallback? onToggleRead;
  final VoidCallback? onDelete;

  const InboxMessageCard({
    super.key,
    required this.message,
    this.showRecipient = true,
    this.onPaste,
    this.onReply,
    this.onToggleRead,
    this.onDelete,
  });

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    return Container(
      padding: const EdgeInsets.all(14),
      decoration: BoxDecoration(
        color: message.read ? c.surface : c.card,
        borderRadius: BorderRadius.circular(16),
        border: Border.all(
          color: message.read
              ? c.border
              : c.accent.withValues(alpha: 0.55),
          width: message.read ? 1 : 1.3,
        ),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Expanded(
                child: Row(
                  children: [
                    Flexible(
                      child: Text(
                        message.senderLabel,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: PulsarFonts.monoStyle(
                          size: 12,
                          weight: FontWeight.w700,
                          color: c.peri,
                        ),
                      ),
                    ),
                    if (showRecipient) ...[
                      Padding(
                        padding: const EdgeInsets.symmetric(horizontal: 5),
                        child: Icon(Icons.arrow_forward, size: 12, color: c.muted),
                      ),
                      Flexible(
                        child: Text(
                          message.to,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: PulsarFonts.monoStyle(
                            size: 12,
                            weight: FontWeight.w700,
                            color: c.peri,
                          ),
                        ),
                      ),
                    ],
                    if (!message.read) ...[
                      const SizedBox(width: 6),
                      Container(
                        width: 7,
                        height: 7,
                        decoration: BoxDecoration(
                          color: c.accent,
                          shape: BoxShape.circle,
                        ),
                      ),
                    ],
                  ],
                ),
              ),
              const SizedBox(width: 8),
              Text(
                formatRelativeTime(message.date),
                style: TextStyle(fontSize: 11, color: c.muted),
              ),
            ],
          ),
          if (message.re != null && message.re!.isNotEmpty) ...[
            const SizedBox(height: 3),
            Text(
              're: ${message.re}',
              style: PulsarFonts.monoStyle(size: 10, color: c.muted),
            ),
          ],
          const SizedBox(height: 6),
          SelectableText(
            message.text,
            style: TextStyle(fontSize: 14, color: c.star, height: 1.35),
          ),
          const SizedBox(height: 10),
          Row(
            crossAxisAlignment: CrossAxisAlignment.center,
            children: [
              Expanded(
                child: Wrap(
                  spacing: 8,
                  runSpacing: 6,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    if (onPaste != null)
                      FilledButton.icon(
                        onPressed: onPaste,
                        icon: const Icon(Icons.terminal, size: 15),
                        label: const Text('Paste into prompt'),
                        style: FilledButton.styleFrom(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 12,
                            vertical: 6,
                          ),
                          textStyle: const TextStyle(
                            fontFamily: PulsarFonts.display,
                            fontSize: 12,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                      ),
                    if (onReply != null)
                      OutlinedButton.icon(
                        onPressed: onReply,
                        icon: const Icon(Icons.reply, size: 15),
                        label: const Text('Reply'),
                        style: OutlinedButton.styleFrom(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 10,
                            vertical: 6,
                          ),
                          textStyle: const TextStyle(
                            fontFamily: PulsarFonts.display,
                            fontSize: 12,
                          ),
                        ),
                      ),
                  ],
                ),
              ),
              PopupMenuButton<String>(
                icon: Icon(Icons.more_horiz, size: 18, color: c.muted),
                onSelected: (choice) {
                  switch (choice) {
                    case 'copy':
                      Clipboard.setData(ClipboardData(text: message.text));
                      PulsarHaptics.tap();
                    case 'read':
                      onToggleRead?.call();
                    case 'delete':
                      onDelete?.call();
                  }
                },
                itemBuilder: (_) => [
                  const PopupMenuItem(value: 'copy', child: Text('Copy text')),
                  if (onToggleRead != null)
                    PopupMenuItem(
                      value: 'read',
                      child: Text(message.read ? 'Mark unread' : 'Mark read'),
                    ),
                  if (onDelete != null) ...[
                    const PopupMenuDivider(),
                    PopupMenuItem(
                      value: 'delete',
                      child: Text('Delete', style: TextStyle(color: c.red)),
                    ),
                  ],
                ],
              ),
            ],
          ),
        ],
      ),
    );
  }
}
