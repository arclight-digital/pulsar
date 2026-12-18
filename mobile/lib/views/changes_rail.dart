import 'package:material_ui/material_ui.dart';
import '../models/pulsar_models.dart';
import '../state/app_state.dart';
import '../theme/pulsar_theme.dart';
import 'diff_view.dart';
import 'inbox_view.dart';

/// Desktop-style right rail for tablet layouts, keeping Changes and per-session
/// Inbox beside the live terminal (docked at >= 1024dp, overlay drawer below).
class ChangesRail extends StatelessWidget {
  final AppState appState;
  final HostConfig host;
  final PulsarSession session;
  final int unreadMessages;
  final int activeTab; // 0 = Changes, 1 = Inbox
  final ValueChanged<int> onSelectTab;
  final VoidCallback onClose;
  final ValueChanged<String> onPasteIntoTerminal;

  const ChangesRail({
    super.key,
    required this.appState,
    required this.host,
    required this.session,
    required this.unreadMessages,
    required this.activeTab,
    required this.onSelectTab,
    required this.onClose,
    required this.onPasteIntoTerminal,
  });

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    return Container(
      key: const ValueKey('pulsar-changes-rail'),
      decoration: BoxDecoration(
        color: c.surface,
        border: Border(left: BorderSide(color: c.border, width: 1)),
      ),
      child: Column(
        children: [
          Padding(
            padding: const EdgeInsets.fromLTRB(10, 8, 6, 8),
            child: Row(
              children: [
                Expanded(
                  child: SegmentedButton<int>(
                    showSelectedIcon: false,
                    style: const ButtonStyle(
                      visualDensity: VisualDensity.compact,
                      tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                    ),
                    segments: [
                      ButtonSegment(
                        value: 0,
                        label: Text(
                          session.snapshots > 0
                              ? 'Changes (${session.snapshots})'
                              : 'Changes',
                        ),
                      ),
                      ButtonSegment(
                        value: 1,
                        label: Text(
                          unreadMessages > 0
                              ? 'Inbox ($unreadMessages)'
                              : 'Inbox',
                        ),
                      ),
                    ],
                    selected: {activeTab.clamp(0, 1)},
                    onSelectionChanged: (set) {
                      PulsarHaptics.selection();
                      onSelectTab(set.first);
                    },
                  ),
                ),
                const SizedBox(width: 4),
                IconButton(
                  key: const ValueKey('pulsar-changes-rail-close'),
                  tooltip: 'Close Changes rail',
                  visualDensity: VisualDensity.compact,
                  icon: Icon(Icons.close, size: 18, color: c.dim),
                  onPressed: () {
                    PulsarHaptics.selection();
                    onClose();
                  },
                ),
              ],
            ),
          ),
          const Divider(height: 1),
          Expanded(
            child: activeTab == 0
                ? DiffView(
                    key: ValueKey('rail-diff-${host.id}-${session.name}'),
                    appState: appState,
                    host: host,
                    session: session,
                    railMode: true,
                    onPasteIntoTerminal: onPasteIntoTerminal,
                  )
                : InboxView(
                    key: ValueKey('rail-inbox-${host.id}-${session.name}'),
                    appState: appState,
                    host: host,
                    session: session,
                  ),
          ),
        ],
      ),
    );
  }
}
