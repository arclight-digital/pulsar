import 'dart:async';
import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import '../state/app_state.dart';
import '../theme/pulsar_theme.dart';
import 'terminal_view.dart';

/// Three-zone tactile accessory bar for coding agents on iOS and Android.
/// Always rendered in Pulsar Dark theme so its keycaps, composer, and popup
/// menus stay harmonious with the dark terminal surface in both OS appearances.
class TerminalAccessoryBar extends StatefulWidget {
  final String sessionName;
  final TerminalControllerBridge bridge;
  final AppState appState;
  final bool tabletMode;

  const TerminalAccessoryBar({
    super.key,
    required this.sessionName,
    required this.bridge,
    required this.appState,
    this.tabletMode = false,
  });

  @override
  State<TerminalAccessoryBar> createState() => _TerminalAccessoryBarState();
}

class _TerminalAccessoryBarState extends State<TerminalAccessoryBar> {
  final _composerController = TextEditingController();
  final _composerFocus = FocusNode();
  bool _showComposer = false;

  @override
  void dispose() {
    _composerController.dispose();
    _composerFocus.dispose();
    super.dispose();
  }

  void _toggleComposer() {
    PulsarHaptics.selection();
    setState(() => _showComposer = !_showComposer);
    if (_showComposer) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) _composerFocus.requestFocus();
      });
    } else {
      _composerFocus.unfocus();
      widget.bridge.showKeyboard();
    }
  }

  void _submitComposer({required bool submit}) {
    final trimmed = _composerController.text.trim();
    if (trimmed.isEmpty) return;
    PulsarHaptics.tap();
    widget.bridge.sendPrompt(trimmed, submit: submit);
    _composerController.clear();
    _composerFocus.unfocus();
    setState(() => _showComposer = false);
  }

  @override
  Widget build(BuildContext context) {
    const c = PulsarColors.dark;
    final keyboardVisible = MediaQuery.viewInsetsOf(context).bottom > 40;
    final isApple = Theme.of(context).platform == TargetPlatform.iOS ||
        Theme.of(context).platform == TargetPlatform.macOS;
    final altLabel = isApple ? '⌥' : 'alt';
    final altSemantic = isApple ? 'Option' : 'Alt';
    final newlineLabel = isApple ? '⌥↩' : 'alt↩';

    return Theme(
      data: PulsarTheme.build(Brightness.dark),
      child: ListenableBuilder(
        listenable: Listenable.merge([widget.bridge, widget.appState]),
        builder: (context, _) {
          final collapsedTablet = widget.tabletMode &&
              !keyboardVisible &&
              !_showComposer &&
              widget.appState.touchKeysCollapsed;

          if (collapsedTablet) {
            return _buildCollapsedTabletBar(c);
          }

          return SafeArea(
            top: false,
            child: Container(
              decoration: BoxDecoration(
                color: c.surface,
                border: Border(
                  top: BorderSide(color: c.border, width: 1),
                ),
              ),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  if (_showComposer) _buildPromptComposer(c),
                  Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 7),
                    child: Row(
                      children: [
                        // Leading pinned anchors: Compose + Esc
                        _KeyPill(
                          prominent: _showComposer,
                          tooltip: _showComposer
                              ? 'Close prompt composer'
                              : 'Compose multi-line prompt',
                          onTap: _toggleComposer,
                          child: Icon(
                            _showComposer ? Icons.close : Icons.chat_bubble_outline,
                            size: 17,
                            color: _showComposer ? c.onAccent : c.star,
                          ),
                        ),
                        const SizedBox(width: 6),
                        _KeyPill(
                          tooltip: 'Escape',
                          onTap: () {
                            widget.bridge.clearModifiers();
                            widget.bridge.sendBytes([0x1B]);
                          },
                          child: Text(
                            'esc',
                            style: PulsarFonts.monoStyle(
                              size: 12,
                              weight: FontWeight.w600,
                              color: c.star,
                            ),
                          ),
                        ),
                        _divider(c),

                        // Center scrollable key rail
                        Expanded(
                          child: SingleChildScrollView(
                            scrollDirection: Axis.horizontal,
                            child: Row(
                              children: [
                                _ModifierPill(
                                  title: 'ctrl',
                                  semanticName: 'Control',
                                  isArmed: widget.bridge.ctrlArmed,
                                  onTap: widget.bridge.toggleCtrl,
                                ),
                                const SizedBox(width: 6),
                                _ModifierPill(
                                  title: altLabel,
                                  semanticName: altSemantic,
                                  isArmed: widget.bridge.altArmed,
                                  onTap: widget.bridge.toggleAlt,
                                ),
                                const SizedBox(width: 6),
                                _KeyPill(
                                  tooltip: 'Tab',
                                  onTap: () => widget.bridge.sendKeyWithModifiers([0x09]),
                                  child: Text(
                                    'tab',
                                    style: PulsarFonts.monoStyle(
                                      size: 12,
                                      weight: FontWeight.w500,
                                      color: c.star,
                                    ),
                                  ),
                                ),
                                const SizedBox(width: 6),
                                _KeyPill(
                                  tooltip: 'Shift Tab',
                                  onTap: () {
                                    widget.bridge.clearModifiers();
                                    widget.bridge.sendBytes([0x1B, 0x5B, 0x5A]);
                                  },
                                  child: Text(
                                    '⇧tab',
                                    style: PulsarFonts.monoStyle(
                                      size: 12,
                                      weight: FontWeight.w500,
                                      color: c.star,
                                    ),
                                  ),
                                ),
                                const SizedBox(width: 6),
                                _KeyPill(
                                  tooltip: 'Insert newline without submitting',
                                  onTap: () {
                                    widget.bridge.clearModifiers();
                                    widget.bridge.sendBytes([0x1B, 0x0D]);
                                  },
                                  child: Text(
                                    newlineLabel,
                                    style: PulsarFonts.monoStyle(
                                      size: 12,
                                      weight: FontWeight.w500,
                                      color: c.star,
                                    ),
                                  ),
                                ),
                                const SizedBox(width: 6),
                                _KeyPill(
                                  tooltip: 'Control C interrupt',
                                  onTap: () {
                                    widget.bridge.clearModifiers();
                                    widget.bridge.sendBytes([0x03]);
                                  },
                                  child: Text(
                                    '^C',
                                    style: PulsarFonts.monoStyle(
                                      size: 12,
                                      weight: FontWeight.w500,
                                      color: c.star,
                                    ),
                                  ),
                                ),
                                const SizedBox(width: 6),
                                _KeyPill(
                                  tooltip: 'Control D',
                                  onTap: () {
                                    widget.bridge.clearModifiers();
                                    widget.bridge.sendBytes([0x04]);
                                  },
                                  child: Text(
                                    '^D',
                                    style: PulsarFonts.monoStyle(
                                      size: 12,
                                      weight: FontWeight.w500,
                                      color: c.star,
                                    ),
                                  ),
                                ),
                                const SizedBox(width: 6),
                                _KeyPill(
                                  tooltip: 'Control L redraw',
                                  onTap: () {
                                    widget.bridge.clearModifiers();
                                    widget.bridge.sendBytes([0x0C]);
                                  },
                                  child: Text(
                                    '^L',
                                    style: PulsarFonts.monoStyle(
                                      size: 12,
                                      weight: FontWeight.w500,
                                      color: c.star,
                                    ),
                                  ),
                                ),
                                const SizedBox(width: 6),
                                _RepeatableArrowPill(
                                  icon: Icons.arrow_back,
                                  tooltip: 'Left arrow',
                                  onFire: () => widget.bridge.sendArrow(TerminalArrow.left),
                                ),
                                const SizedBox(width: 5),
                                _RepeatableArrowPill(
                                  icon: Icons.arrow_downward,
                                  tooltip: 'Down arrow',
                                  onFire: () => widget.bridge.sendArrow(TerminalArrow.down),
                                ),
                                const SizedBox(width: 5),
                                _RepeatableArrowPill(
                                  icon: Icons.arrow_upward,
                                  tooltip: 'Up arrow',
                                  onFire: () => widget.bridge.sendArrow(TerminalArrow.up),
                                ),
                                const SizedBox(width: 5),
                                _RepeatableArrowPill(
                                  icon: Icons.arrow_forward,
                                  tooltip: 'Right arrow',
                                  onFire: () => widget.bridge.sendArrow(TerminalArrow.right),
                                ),
                                const SizedBox(width: 6),
                                _buildFnMenu(c),
                                const SizedBox(width: 6),
                                _KeyPill(
                                  tooltip: 'Paste clipboard',
                                  onTap: () async {
                                    final data = await Clipboard.getData(Clipboard.kTextPlain);
                                    final text = data?.text;
                                    if (text != null && text.isNotEmpty) {
                                      widget.bridge.sendPaste(text);
                                    }
                                  },
                                  child: Icon(
                                    Icons.content_paste_rounded,
                                    size: 16,
                                    color: c.star,
                                  ),
                                ),
                                const SizedBox(width: 6),
                                _buildFontSizeMenu(c),
                              ],
                            ),
                          ),
                        ),

                        _divider(c),

                        // Trailing pinned: Show / Hide Keyboard (plus tablet collapse)
                        if (widget.tabletMode &&
                            !keyboardVisible &&
                            !_showComposer) ...[
                          _KeyPill(
                            key: const ValueKey('toggle-touch-keys'),
                            tooltip: 'Hide touch keys',
                            onTap: () =>
                                widget.appState.setTouchKeysCollapsed(true),
                            child: Icon(
                              Icons.keyboard_arrow_down_rounded,
                              size: 18,
                              color: c.dim,
                            ),
                          ),
                          const SizedBox(width: 6),
                        ],
                        _KeyPill(
                          tooltip: (keyboardVisible || _showComposer)
                              ? 'Hide keyboard'
                              : 'Show keyboard',
                          onTap: () {
                            if (keyboardVisible || _showComposer) {
                              _composerFocus.unfocus();
                              widget.bridge.hideKeyboard();
                            } else {
                              widget.bridge.showKeyboard();
                            }
                          },
                          child: Icon(
                            (keyboardVisible || _showComposer)
                                ? Icons.keyboard_hide_rounded
                                : Icons.keyboard_rounded,
                            size: 18,
                            color: c.star,
                          ),
                        ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
          );
        },
      ),
    );
  }

  Widget _buildCollapsedTabletBar(PulsarColors c) {
    return SafeArea(
      top: false,
      child: Container(
        key: const ValueKey('tablet-accessory-collapsed'),
        decoration: BoxDecoration(
          color: c.surface,
          border: Border(
            top: BorderSide(color: c.border, width: 1),
          ),
        ),
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
        child: Row(
          children: [
            _CompactBarAction(
              icon: Icons.chat_bubble_outline,
              label: 'Prompt',
              tooltip: 'Compose multi-line prompt',
              onTap: _toggleComposer,
            ),
            const SizedBox(width: 6),
            _CompactBarAction(
              label: 'esc',
              mono: true,
              tooltip: 'Escape',
              onTap: () {
                widget.bridge.clearModifiers();
                widget.bridge.sendBytes([0x1B]);
              },
            ),
            const SizedBox(width: 6),
            _CompactBarAction(
              icon: Icons.content_paste_rounded,
              label: 'Paste',
              tooltip: 'Paste clipboard',
              onTap: () async {
                final data = await Clipboard.getData(Clipboard.kTextPlain);
                final text = data?.text;
                if (text != null && text.isNotEmpty) {
                  widget.bridge.sendPaste(text);
                }
              },
            ),
            const SizedBox(width: 6),
            _buildCompactFontSizeMenu(c),
            const Spacer(),
            _CompactBarAction(
              key: const ValueKey('toggle-touch-keys'),
              icon: Icons.keyboard_rounded,
              label: 'Touch keys',
              tooltip: 'Show touch key rail',
              onTap: () => widget.appState.setTouchKeysCollapsed(false),
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildCompactFontSizeMenu(PulsarColors c) {
    final size = widget.appState.terminalFontSize;
    return PopupMenuButton<String>(
      tooltip: 'Terminal text size (${size.round()} pt)',
      onSelected: (choice) {
        PulsarHaptics.tap();
        switch (choice) {
          case 'inc':
            widget.appState.setTerminalFontSize(size + 1);
          case 'dec':
            widget.appState.setTerminalFontSize(size - 1);
          case 'reset':
            widget.appState.setTerminalFontSize(13);
        }
      },
      itemBuilder: (_) => [
        PopupMenuItem(
          value: 'inc',
          enabled: size < 19,
          child: Text('Larger text (${(size + 1).clamp(10, 19).round()} pt)'),
        ),
        PopupMenuItem(
          value: 'dec',
          enabled: size > 10,
          child: Text('Smaller text (${(size - 1).clamp(10, 19).round()} pt)'),
        ),
        const PopupMenuDivider(),
        PopupMenuItem(
          value: 'reset',
          enabled: size != 13,
          child: const Text('Reset to 13 pt'),
        ),
      ],
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 5),
        decoration: BoxDecoration(
          color: c.elevated,
          borderRadius: BorderRadius.circular(8),
          border: Border.all(color: c.border),
        ),
        child: Text(
          'Aa',
          style: PulsarFonts.monoStyle(
            size: 11,
            weight: FontWeight.w500,
            color: c.star,
          ),
        ),
      ),
    );
  }

  Widget _divider(PulsarColors c) {
    return Container(
      margin: const EdgeInsets.symmetric(horizontal: 6),
      width: 1,
      height: 24,
      color: c.border,
    );
  }

  Widget _buildPromptComposer(PulsarColors c) {
    final canSend = _composerController.text.trim().isNotEmpty;
    return Padding(
      padding: const EdgeInsets.fromLTRB(10, 8, 10, 2),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.end,
        children: [
          Expanded(
            child: TextField(
              controller: _composerController,
              focusNode: _composerFocus,
              minLines: 1,
              maxLines: 5,
              style: TextStyle(fontSize: 14, color: c.star),
              textInputAction: TextInputAction.newline,
              onChanged: (_) => setState(() {}),
              decoration: InputDecoration(
                hintText: 'Prompt ${widget.sessionName}…',
                isDense: true,
                fillColor: c.elevated,
                contentPadding: const EdgeInsets.symmetric(
                  horizontal: 14,
                  vertical: 10,
                ),
                border: OutlineInputBorder(
                  borderRadius: BorderRadius.circular(20),
                  borderSide: BorderSide(color: c.border),
                ),
              ),
            ),
          ),
          const SizedBox(width: 8),
          GestureDetector(
            onLongPress: canSend ? () => _submitComposer(submit: false) : null,
            child: Tooltip(
              message: 'Send (long-press to paste without Enter)',
              child: FilledButton(
                onPressed: canSend ? () => _submitComposer(submit: true) : null,
                style: FilledButton.styleFrom(
                  shape: const CircleBorder(),
                  padding: const EdgeInsets.all(10),
                  minimumSize: const Size(42, 42),
                ),
                child: const Icon(Icons.arrow_upward, size: 19),
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildFnMenu(PulsarColors c) {
    const entries = <(String, String)>[
      ('Scroll history up', '\x1B[9001~'),
      ('Scroll history down', '\x1B[9002~'),
      ('Exit history scroll', '\x1B[9003~'),
      ('Home', '\x1B[H'),
      ('End', '\x1B[F'),
      ('Page Up', '\x1B[5~'),
      ('Page Down', '\x1B[6~'),
      ('Reverse search (^R)', '\x12'),
      ('Start of line (^A)', '\x01'),
      ('End of line (^E)', '\x05'),
      ('Delete word (^W)', '\x17'),
      ('Clear line (^U)', '\x15'),
      ('F1', '\x1BOP'),
      ('F2', '\x1BOQ'),
      ('F3', '\x1BOR'),
      ('F4', '\x1BOS'),
      ('F5', '\x1B[15~'),
      ('F6', '\x1B[17~'),
      ('F7', '\x1B[18~'),
      ('F8', '\x1B[19~'),
      ('F9', '\x1B[20~'),
      ('F10', '\x1B[21~'),
      ('F11', '\x1B[23~'),
      ('F12', '\x1B[24~'),
    ];

    return PopupMenuButton<String>(
      tooltip: 'Function, navigation, and history keys',
      onSelected: (seq) {
        PulsarHaptics.tap();
        widget.bridge.clearModifiers();
        widget.bridge.sendString(seq);
      },
      itemBuilder: (_) => [
        for (final (label, seq) in entries)
          PopupMenuItem(
            value: seq,
            height: 40,
            child: Text(label, style: PulsarFonts.monoStyle(size: 12, color: c.star)),
          ),
      ],
      child: _KeyPillVisual(
        child: Text(
          'fn',
          style: PulsarFonts.monoStyle(size: 12, weight: FontWeight.w500, color: c.star),
        ),
      ),
    );
  }

  Widget _buildFontSizeMenu(PulsarColors c) {
    final size = widget.appState.terminalFontSize;
    return PopupMenuButton<String>(
      tooltip: 'Terminal text size (${size.round()} pt)',
      onSelected: (choice) {
        PulsarHaptics.tap();
        switch (choice) {
          case 'inc':
            widget.appState.setTerminalFontSize(size + 1);
          case 'dec':
            widget.appState.setTerminalFontSize(size - 1);
          case 'reset':
            widget.appState.setTerminalFontSize(13);
        }
      },
      itemBuilder: (_) => [
        PopupMenuItem(
          value: 'inc',
          enabled: size < 19,
          child: Text('Larger text (${(size + 1).clamp(10, 19).round()} pt)'),
        ),
        PopupMenuItem(
          value: 'dec',
          enabled: size > 10,
          child: Text('Smaller text (${(size - 1).clamp(10, 19).round()} pt)'),
        ),
        const PopupMenuDivider(),
        PopupMenuItem(
          value: 'reset',
          enabled: size != 13,
          child: const Text('Reset to 13 pt'),
        ),
      ],
      child: _KeyPillVisual(
        child: Text(
          'Aa',
          style: PulsarFonts.monoStyle(size: 12, weight: FontWeight.w500, color: c.star),
        ),
      ),
    );
  }
}

class _KeyPillVisual extends StatelessWidget {
  final Widget child;
  final bool prominent;

  const _KeyPillVisual({required this.child, this.prominent = false});

  @override
  Widget build(BuildContext context) {
    const c = PulsarColors.dark;
    return Container(
      constraints: const BoxConstraints(minWidth: 38, minHeight: 38),
      padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 7),
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: prominent ? c.accent : c.elevated,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(
          color: prominent ? c.accent : c.border,
          width: 1,
        ),
      ),
      child: child,
    );
  }
}

class _KeyPill extends StatelessWidget {
  final Widget child;
  final String tooltip;
  final bool prominent;
  final VoidCallback onTap;

  const _KeyPill({
    super.key,
    required this.child,
    required this.tooltip,
    required this.onTap,
    this.prominent = false,
  });

  @override
  Widget build(BuildContext context) {
    return Semantics(
      button: true,
      label: tooltip,
      child: Tooltip(
        message: tooltip,
        child: Material(
          color: Colors.transparent,
          child: InkWell(
            borderRadius: BorderRadius.circular(12),
            onTap: () {
              PulsarHaptics.tap();
              onTap();
            },
            child: _KeyPillVisual(prominent: prominent, child: child),
          ),
        ),
      ),
    );
  }
}

class _ModifierPill extends StatelessWidget {
  final String title;
  final String semanticName;
  final bool isArmed;
  final VoidCallback onTap;

  const _ModifierPill({
    required this.title,
    required this.semanticName,
    required this.isArmed,
    required this.onTap,
  });

  @override
  Widget build(BuildContext context) {
    const c = PulsarColors.dark;
    return Semantics(
      button: true,
      selected: isArmed,
      label: '$semanticName modifier${isArmed ? ', armed' : ''}',
      child: Material(
        color: Colors.transparent,
        child: InkWell(
          borderRadius: BorderRadius.circular(12),
          onTap: () {
            PulsarHaptics.selection();
            onTap();
          },
          child: _KeyPillVisual(
            prominent: isArmed,
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                if (isArmed) ...[
                  Container(
                    width: 6,
                    height: 6,
                    decoration: BoxDecoration(color: c.onAccent, shape: BoxShape.circle),
                  ),
                  const SizedBox(width: 5),
                ],
                Text(
                  title,
                  style: PulsarFonts.monoStyle(
                    size: 12,
                    weight: FontWeight.w700,
                    color: isArmed ? c.onAccent : c.star,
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

/// Scroll-safe hold-to-repeat arrow key: quick tap fires once; holding down
/// fires smoothly at ~13 Hz without interfering with horizontal scrolling.
class _RepeatableArrowPill extends StatefulWidget {
  final IconData icon;
  final String tooltip;
  final VoidCallback onFire;

  const _RepeatableArrowPill({
    required this.icon,
    required this.tooltip,
    required this.onFire,
  });

  @override
  State<_RepeatableArrowPill> createState() => _RepeatableArrowPillState();
}

class _RepeatableArrowPillState extends State<_RepeatableArrowPill> {
  Timer? _timer;
  bool _holding = false;

  void _stop() {
    _timer?.cancel();
    _timer = null;
    if (_holding && mounted) setState(() => _holding = false);
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    const c = PulsarColors.dark;
    return Semantics(
      button: true,
      label: widget.tooltip,
      child: Tooltip(
        message: widget.tooltip,
        child: GestureDetector(
          onTap: () {
            PulsarHaptics.tap();
            widget.onFire();
          },
          onLongPressStart: (_) {
            setState(() => _holding = true);
            PulsarHaptics.tap();
            widget.onFire();
            _timer?.cancel();
            _timer = Timer.periodic(const Duration(milliseconds: 75), (_) {
              widget.onFire();
            });
          },
          onLongPressEnd: (_) => _stop(),
          onLongPressCancel: _stop,
          child: AnimatedScale(
            scale: _holding ? 0.92 : 1.0,
            duration: const Duration(milliseconds: 90),
            child: _KeyPillVisual(
              prominent: _holding,
              child: Icon(
                widget.icon,
                size: 16,
                color: _holding ? c.onAccent : c.star,
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _CompactBarAction extends StatelessWidget {
  final IconData? icon;
  final String label;
  final String tooltip;
  final bool mono;
  final VoidCallback onTap;

  const _CompactBarAction({
    super.key,
    this.icon,
    required this.label,
    required this.tooltip,
    this.mono = false,
    required this.onTap,
  });

  @override
  Widget build(BuildContext context) {
    const c = PulsarColors.dark;
    return Semantics(
      button: true,
      label: tooltip,
      child: Tooltip(
        message: tooltip,
        child: Material(
          color: Colors.transparent,
          child: InkWell(
            borderRadius: BorderRadius.circular(8),
            onTap: () {
              PulsarHaptics.tap();
              onTap();
            },
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 5),
              decoration: BoxDecoration(
                color: c.elevated,
                borderRadius: BorderRadius.circular(8),
                border: Border.all(color: c.border),
              ),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  if (icon != null) ...[
                    Icon(icon, size: 13.5, color: c.star),
                    const SizedBox(width: 5),
                  ],
                  Text(
                    label,
                    style: mono
                        ? PulsarFonts.monoStyle(
                            size: 11,
                            weight: FontWeight.w600,
                            color: c.star,
                          )
                        : TextStyle(
                            fontFamily: PulsarFonts.display,
                            fontSize: 11.5,
                            fontWeight: FontWeight.w500,
                            color: c.star,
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
