import 'package:material_ui/material_ui.dart';
import '../models/pulsar_models.dart';
import '../state/app_state.dart';
import '../theme/pulsar_theme.dart';
import '../theme/session_glyph.dart';
import 'inbox_view.dart';
import 'session_detail_screen.dart';

/// Unified Inbox across sessions on the selected Pulsar machine (or all paired
/// machines when `appState.allHostsMode` is active): Waiting (grouped by target
/// session) and All.
class GlobalInboxScreen extends StatefulWidget {
  final AppState appState;
  final HostConfig? host;
  final bool embedded;

  const GlobalInboxScreen({
    super.key,
    required this.appState,
    this.host,
    this.embedded = false,
  });

  @override
  State<GlobalInboxScreen> createState() => _GlobalInboxScreenState();
}

class _GlobalInboxScreenState extends State<GlobalInboxScreen> {
  int _tab = 0; // 0 = Waiting, 1 = All

  void _openSession(String name, {String? hostId}) {
    PulsarHaptics.selection();
    final targetHost = widget.appState.hostById(hostId) ??
        widget.host ??
        widget.appState.selectedHost;
    widget.appState.selectDestination(
      SessionDestination(name, hostId: targetHost?.id),
    );
    if (!widget.embedded && targetHost != null) {
      Navigator.of(context).pushReplacement(
        MaterialPageRoute<void>(
          builder: (_) => SessionDetailScreen(
            appState: widget.appState,
            host: targetHost,
            sessionName: name,
          ),
        ),
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    return ListenableBuilder(
      listenable: widget.appState,
      builder: (context, _) {
        final waiting = widget.appState.waitingMessages;
        final all = widget.appState.messages;

        final innerColumn = Column(
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(14, 6, 14, 8),
              child: SegmentedButton<int>(
                showSelectedIcon: false,
                segments: [
                  ButtonSegment(
                    value: 0,
                    label: Text(
                      waiting.isEmpty ? 'Waiting' : 'Waiting (${waiting.length})',
                    ),
                  ),
                  ButtonSegment(
                    value: 1,
                    label: Text('All (${all.length})'),
                  ),
                ],
                selected: {_tab},
                onSelectionChanged: (set) {
                  PulsarHaptics.selection();
                  setState(() => _tab = set.first);
                },
              ),
            ),
            Expanded(
              child: RefreshIndicator(
                color: c.accent,
                onRefresh: () => widget.appState.refresh(),
                child: _tab == 0
                    ? _buildWaiting(context, waiting)
                    : _buildAll(context, all),
              ),
            ),
          ],
        );

        final body = widget.embedded
            ? Center(
                child: ConstrainedBox(
                  constraints: const BoxConstraints(maxWidth: 820),
                  child: innerColumn,
                ),
              )
            : innerColumn;

        final titleText = widget.appState.allHostsMode
            ? 'Inbox · All machines'
            : 'Inbox';

        final scaffold = Scaffold(
          backgroundColor: Colors.transparent,
          appBar: AppBar(
            automaticallyImplyLeading: !widget.embedded,
            title: Text(titleText),
            actions: [
              IconButton(
                tooltip: 'Refresh inbox',
                onPressed: () {
                  PulsarHaptics.tap();
                  widget.appState.refresh();
                },
                icon: const Icon(Icons.refresh),
              ),
            ],
          ),
          body: body,
        );
        return widget.embedded ? scaffold : PulsarBackdrop(child: scaffold);
      },
    );
  }

  Widget _buildWaiting(BuildContext context, List<PulsarMessage> waiting) {
    final c = PulsarColors.of(context);
    if (waiting.isEmpty) {
      return ListView(
        children: [
          const SizedBox(height: 80),
          Icon(Icons.inbox_outlined, size: 48, color: c.muted),
          const SizedBox(height: 12),
          Center(
            child: Text(
              'Nothing waiting',
              style: PulsarFonts.displayStyle(size: 18, color: c.star),
            ),
          ),
          const SizedBox(height: 6),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 36),
            child: Text(
              "Messages from other sessions wait here until you paste them into an agent's prompt or mark them read.",
              textAlign: TextAlign.center,
              style: TextStyle(fontSize: 13, color: c.dim, height: 1.4),
            ),
          ),
        ],
      );
    }

    final multiHost = widget.appState.allHostsMode;
    final grouped = <String, List<PulsarMessage>>{};
    for (final m in waiting) {
      final key = sessionPoolKey(m.hostId ?? widget.host?.id ?? 'default', m.to);
      grouped.putIfAbsent(key, () => []).add(m);
    }
    final keys = grouped.keys.toList()..sort();

    return ListView.separated(
      padding: const EdgeInsets.all(14),
      itemCount: keys.length,
      separatorBuilder: (_, __) => const SizedBox(height: 12),
      itemBuilder: (context, index) {
        final key = keys[index];
        final items = grouped[key]!..sort((a, b) => a.at.compareTo(b.at));
        final first = items.first;
        final sessionName = first.to;
        final hostId = first.hostId ?? widget.host?.id;
        final hostLabel = first.hostLabel ?? widget.host?.label;
        final session =
            widget.appState.findSession(sessionName, hostId: hostId);

        return Container(
          padding: const EdgeInsets.all(14),
          decoration: BoxDecoration(
            color: c.card,
            borderRadius: BorderRadius.circular(20),
            border: Border.all(color: c.border),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Row(
                children: [
                  SessionGlyph(
                    seed: session?.iconSeed ?? sessionName,
                    state: session?.state ?? SessionState.running,
                    size: 30,
                  ),
                  const SizedBox(width: 10),
                  Expanded(
                    child: GestureDetector(
                      onTap: () => _openSession(sessionName, hostId: hostId),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Row(
                            children: [
                              Flexible(
                                child: Text(
                                  session?.displayTitle ?? sessionName,
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                  style: PulsarFonts.displayStyle(
                                    size: 15,
                                    color: c.star,
                                  ),
                                ),
                              ),
                              if (multiHost && hostLabel != null) ...[
                                const SizedBox(width: 6),
                                Container(
                                  padding: const EdgeInsets.symmetric(
                                    horizontal: 6,
                                    vertical: 1,
                                  ),
                                  decoration: BoxDecoration(
                                    color: c.deep,
                                    borderRadius: BorderRadius.circular(999),
                                  ),
                                  child: Text(
                                    hostLabel,
                                    style: PulsarFonts.monoStyle(
                                      size: 10,
                                      color: c.dim,
                                    ),
                                  ),
                                ),
                              ],
                            ],
                          ),
                          Text(
                            items.length == 1
                                ? '1 message waiting'
                                : '${items.length} messages waiting',
                            style: TextStyle(fontSize: 11, color: c.accent),
                          ),
                        ],
                      ),
                    ),
                  ),
                  TextButton(
                    onPressed: () => widget.appState.markMessagesRead(
                      items.map((m) => m.id).toList(),
                      read: true,
                      hostOverride: widget.appState.hostById(hostId),
                    ),
                    child: const Text('Mark read'),
                  ),
                ],
              ),
              const SizedBox(height: 10),
              for (final msg in items) ...[
                InboxMessageCard(
                  message: msg,
                  showRecipient: false,
                  onPaste: () async {
                    final pasted =
                        await widget.appState.takeAndPasteMessage(msg);
                    if (pasted && mounted) {
                      _openSession(msg.to, hostId: msg.hostId ?? hostId);
                    }
                  },
                  onToggleRead: () => widget.appState.markMessagesRead(
                    [msg.id],
                    read: !msg.read,
                    hostOverride: widget.appState.hostForMessage(msg),
                  ),
                  onDelete: () => widget.appState.deleteMessages(
                    [msg.id],
                    hostOverride: widget.appState.hostForMessage(msg),
                  ),
                ),
                const SizedBox(height: 8),
              ],
            ],
          ),
        );
      },
    );
  }

  Widget _buildAll(BuildContext context, List<PulsarMessage> all) {
    final c = PulsarColors.of(context);
    if (all.isEmpty) {
      final scope = widget.appState.allHostsMode || widget.host == null
          ? 'Messages between sessions appear here.'
          : 'Messages between sessions on ${widget.host!.label} appear here.';
      return ListView(
        children: [
          const SizedBox(height: 80),
          Icon(Icons.inbox_outlined, size: 48, color: c.muted),
          const SizedBox(height: 12),
          Center(
            child: Text(
              'No messages',
              style: PulsarFonts.displayStyle(size: 18, color: c.star),
            ),
          ),
          const SizedBox(height: 6),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 28),
            child: Text(
              scope,
              textAlign: TextAlign.center,
              style: TextStyle(fontSize: 13, color: c.dim),
            ),
          ),
        ],
      );
    }

    return ListView.separated(
      padding: const EdgeInsets.all(14),
      itemCount: all.length,
      separatorBuilder: (_, __) => const SizedBox(height: 10),
      itemBuilder: (context, index) {
        final msg = all[index];
        return InboxMessageCard(
          message: msg,
          showRecipient: true,
          onPaste: msg.isWaiting
              ? () async {
                  final pasted =
                      await widget.appState.takeAndPasteMessage(msg);
                  if (pasted && mounted) {
                    _openSession(msg.to, hostId: msg.hostId);
                  }
                }
              : null,
          onToggleRead: () => widget.appState.markMessagesRead(
            [msg.id],
            read: !msg.read,
            hostOverride: widget.appState.hostForMessage(msg),
          ),
          onDelete: () => widget.appState.deleteMessages(
            [msg.id],
            hostOverride: widget.appState.hostForMessage(msg),
          ),
        );
      },
    );
  }
}
