import 'package:collection/collection.dart';
import 'package:material_ui/material_ui.dart';
import 'package:xterm/xterm.dart';
import '../models/pulsar_models.dart';
import '../state/app_state.dart';
import '../state/terminal_pool.dart';
import '../theme/pulsar_theme.dart';
import 'terminal_view.dart';

/// Desktop-style integrated bottom shell split (`Ctrl/Cmd+\``) docked beneath
/// the agent terminal on tablet viewports, backed by `AppState.terminalPool`.
class ShellSplitPanel extends StatefulWidget {
  final AppState appState;
  final HostConfig host;
  final PulsarSession session;
  final double height;
  final ValueChanged<double> onResize;
  final VoidCallback onClose;

  const ShellSplitPanel({
    super.key,
    required this.appState,
    required this.host,
    required this.session,
    required this.height,
    required this.onResize,
    required this.onClose,
  });

  @override
  State<ShellSplitPanel> createState() => _ShellSplitPanelState();
}

class _ShellSplitPanelState extends State<ShellSplitPanel> {
  late PooledTerminal _entry;

  String get _directory =>
      (widget.session.dir != null && widget.session.dir!.isNotEmpty)
          ? widget.session.dir!
          : (widget.session.project ?? '~');

  @override
  void initState() {
    super.initState();
    _acquire();
  }

  @override
  void didUpdateWidget(covariant ShellSplitPanel oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.host.id != widget.host.id ||
        oldWidget.session.name != widget.session.name) {
      _acquire();
    }
  }

  void _acquire() {
    _entry = widget.appState.terminalPool.acquireShell(
      host: widget.host,
      sessionName: widget.session.name,
      directory: _directory,
      transport: widget.appState.transportFor(widget.host),
    );
  }

  @override
  Widget build(BuildContext context) {
    const c = PulsarColors.dark;
    final folderLabel = _directory
            .split('/')
            .where((p) => p.isNotEmpty)
            .lastOrNull ??
        '~';

    return Theme(
      data: PulsarTheme.build(Brightness.dark),
      child: SizedBox(
        key: const ValueKey('pulsar-shell-split'),
        height: widget.height,
        child: ColoredBox(
          color: PulsarColors.terminalBackground,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              // Draggable vertical resize handle
              MouseRegion(
                cursor: SystemMouseCursors.resizeRow,
                child: GestureDetector(
                  behavior: HitTestBehavior.opaque,
                  onVerticalDragUpdate: (details) {
                    widget.onResize(widget.height - details.delta.dy);
                  },
                  child: Container(
                    height: 8,
                    decoration: BoxDecoration(
                      color: c.surface,
                      border: Border(
                        top: BorderSide(color: c.border, width: 1),
                      ),
                    ),
                    alignment: Alignment.center,
                    child: Container(
                      width: 36,
                      height: 3,
                      decoration: BoxDecoration(
                        color: c.border,
                        borderRadius: BorderRadius.circular(999),
                      ),
                    ),
                  ),
                ),
              ),
              // Compact shell tab bar matching desktop Agents' `.shell-tabs`
              Container(
                height: 32,
                padding: const EdgeInsets.symmetric(horizontal: 10),
                decoration: BoxDecoration(
                  color: c.surface,
                  border: Border(
                    bottom: BorderSide(color: c.border, width: 1),
                  ),
                ),
                child: ListenableBuilder(
                  listenable: _entry.bridge,
                  builder: (context, _) {
                    final status = _entry.bridge.status;
                    final dotColor = switch (status) {
                      TerminalConnectionStatus.connected => c.green,
                      TerminalConnectionStatus.connecting => c.accent,
                      TerminalConnectionStatus.disconnected => c.orange,
                    };
                    return Row(
                      children: [
                        Container(
                          width: 7,
                          height: 7,
                          decoration: BoxDecoration(
                            color: dotColor,
                            shape: BoxShape.circle,
                          ),
                        ),
                        const SizedBox(width: 7),
                        Icon(Icons.terminal, size: 14, color: c.dim),
                        const SizedBox(width: 6),
                        Text(
                          'Shell',
                          style: PulsarFonts.displayStyle(
                            size: 12,
                            weight: FontWeight.w600,
                            color: c.star,
                          ),
                        ),
                        Padding(
                          padding: const EdgeInsets.symmetric(horizontal: 6),
                          child: Text(
                            '·',
                            style: TextStyle(color: c.muted),
                          ),
                        ),
                        Expanded(
                          child: Text(
                            folderLabel,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: PulsarFonts.monoStyle(
                              size: 11,
                              color: c.dim,
                            ),
                          ),
                        ),
                        IconButton(
                          tooltip: 'Reconnect shell',
                          visualDensity: VisualDensity.compact,
                          constraints: const BoxConstraints(
                            minWidth: 28,
                            minHeight: 28,
                          ),
                          padding: EdgeInsets.zero,
                          icon: Icon(Icons.refresh, size: 15, color: c.dim),
                          onPressed: () {
                            PulsarHaptics.tap();
                            widget.appState.terminalPool.reconnectShell(
                              host: widget.host,
                              sessionName: widget.session.name,
                              directory: _directory,
                              transport: widget.appState.transportFor(widget.host),
                            );
                          },
                        ),
                        IconButton(
                          key: const ValueKey('pulsar-shell-split-close'),
                          tooltip: 'Hide shell',
                          visualDensity: VisualDensity.compact,
                          constraints: const BoxConstraints(
                            minWidth: 28,
                            minHeight: 28,
                          ),
                          padding: EdgeInsets.zero,
                          icon: Icon(Icons.close, size: 16, color: c.dim),
                          onPressed: () {
                            PulsarHaptics.selection();
                            widget.onClose();
                          },
                        ),
                      ],
                    );
                  },
                ),
              ),
              Expanded(
                child: ListenableBuilder(
                  listenable: widget.appState,
                  builder: (context, _) {
                    return TerminalView(
                      _entry.bridge.terminal,
                      focusNode: _entry.bridge.focusNode,
                      theme: PulsarColors.terminalTheme,
                      textStyle: TerminalStyle(
                        fontFamily: PulsarFonts.mono,
                        fontSize: widget.appState.terminalFontSize,
                      ),
                      autofocus: false,
                      deleteDetection: true,
                      keyboardType: TextInputType.multiline,
                      padding: const EdgeInsets.symmetric(
                        horizontal: 8,
                        vertical: 4,
                      ),
                    );
                  },
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
