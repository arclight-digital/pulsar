import 'dart:async';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import '../state/app_state.dart';
import '../theme/pulsar_theme.dart';
import 'terminal_view.dart';

/// Three-zone tactile accessory bar for coding agents on iOS and Android:
/// - Leading pinned: Compose prompt (dictation / multiline) + Esc
/// - Center scrollable: sticky Ctrl & Alt modifiers, Tab, Shift-Tab, Alt-Return
///   (newline without submitting), ^C/^D/^L, hold-to-repeat arrows, Fn/tmux
///   menu, Paste, and Aa font-size menu
/// - Trailing pinned: live Show / Hide Keyboard toggle
class TerminalAccessoryBar extends StatefulWidget {
  final String sessionName;
  final TerminalControllerBridge bridge;
  final AppState appState;

  const TerminalAccessoryBar({
    super.key,
    required this.sessionName,
    required this.bridge,
    required this.appState,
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

    return ListenableBuilder(
      listenable: Listenable.merge([widget.bridge, widget.appState]),
      builder: (context, _) {
        return SafeArea(
          top: false,
          child: Container(
            decoration: BoxDecoration(
              color: PulsarColors.terminalBackground,
              border: Border(
                top: BorderSide(
                  color: c.muted.withValues(alpha: 0.2),
                  width: 0.5,
                ),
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
                          size: 16,
                          color: _showComposer ? c.ink : c.star,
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
                            weight: FontWeight.w500,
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
                                isArmed: widget.bridge.ctrlArmed,
                                onTap: widget.bridge.toggleCtrl,
                              ),
                              const SizedBox(width: 6),
                              _ModifierPill(
                                title: '⌥',
                                isArmed: widget.bridge.altArmed,
                                onTap: widget.bridge.toggleAlt,
                              ),
                              const SizedBox(width: 6),
                              _KeyPill(
                                tooltip: 'Tab',
                                onTap: () => widget.bridge.sendKeyWithModifiers([0x09]),
                                child: Text(
                                  'tab',
                                  style: PulsarFonts.monoStyle(size: 12, color: c.star),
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
                                  style: PulsarFonts.monoStyle(size: 12, color: c.star),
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
                                  '⌥↩',
                                  style: PulsarFonts.monoStyle(size: 12, color: c.star),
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
                                  style: PulsarFonts.monoStyle(size: 12, color: c.star),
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
                                  style: PulsarFonts.monoStyle(size: 12, color: c.star),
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
                                  style: PulsarFonts.monoStyle(size: 12, color: c.star),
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
                                  size: 15,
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

                      // Trailing pinned: Show / Hide Keyboard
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
                          size: 17,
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
    );
  }

  Widget _divider(PulsarColors c) {
    return Container(
      margin: const EdgeInsets.symmetric(horizontal: 6),
      width: 1,
      height: 22,
      color: c.muted.withValues(alpha: 0.28),
    );
  }

  Widget _buildPromptComposer(PulsarColors c) {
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
                hintStyle: TextStyle(color: c.muted, fontSize: 14),
                isDense: true,
                filled: true,
                fillColor: c.card,
                contentPadding: const EdgeInsets.symmetric(
                  horizontal: 14,
                  vertical: 10,
                ),
                border: OutlineInputBorder(
                  borderRadius: BorderRadius.circular(20),
                  borderSide: BorderSide(color: c.muted.withValues(alpha: 0.25)),
                ),
              ),
            ),
          ),
          const SizedBox(width: 8),
          GestureDetector(
            onLongPress: _composerController.text.trim().isEmpty
                ? null
                : () => _submitComposer(submit: false),
            child: Tooltip(
              message: 'Send (long-press to paste without Enter)',
              child: FilledButton(
                onPressed: _composerController.text.trim().isEmpty
                    ? null
                    : () => _submitComposer(submit: true),
                style: FilledButton.styleFrom(
                  shape: const CircleBorder(),
                  padding: const EdgeInsets.all(10),
                  minimumSize: const Size(38, 38),
                ),
                child: const Icon(Icons.arrow_upward, size: 18),
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildFnMenu(PulsarColors c) {
    const entries = <(String, String)>[
      ('tmux scroll mode (^B [)', '\x02['),
      ('Exit tmux scroll (q)', 'q'),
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
      tooltip: 'Function, navigation, and tmux keys',
      onSelected: (seq) {
        PulsarHaptics.tap();
        widget.bridge.clearModifiers();
        widget.bridge.sendString(seq);
      },
      itemBuilder: (_) => [
        for (final (label, seq) in entries)
          PopupMenuItem(
            value: seq,
            height: 36,
            child: Text(label, style: PulsarFonts.monoStyle(size: 12)),
          ),
      ],
      child: _KeyPillVisual(
        child: Text(
          'fn',
          style: PulsarFonts.monoStyle(size: 12, color: c.star),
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
          style: PulsarFonts.monoStyle(size: 12, color: c.star),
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
      constraints: const BoxConstraints(minWidth: 34, minHeight: 32),
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: prominent ? c.accent : c.card,
        borderRadius: BorderRadius.circular(999),
        border: Border.all(
          color: prominent
              ? c.accent
              : Colors.white.withValues(alpha: 0.12),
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
    required this.child,
    required this.tooltip,
    required this.onTap,
    this.prominent = false,
  });

  @override
  Widget build(BuildContext context) {
    return Tooltip(
      message: tooltip,
      child: InkWell(
        borderRadius: BorderRadius.circular(999),
        onTap: () {
          PulsarHaptics.tap();
          onTap();
        },
        child: _KeyPillVisual(prominent: prominent, child: child),
      ),
    );
  }
}

class _ModifierPill extends StatelessWidget {
  final String title;
  final bool isArmed;
  final VoidCallback onTap;

  const _ModifierPill({
    required this.title,
    required this.isArmed,
    required this.onTap,
  });

  @override
  Widget build(BuildContext context) {
    const c = PulsarColors.dark;
    return InkWell(
      borderRadius: BorderRadius.circular(999),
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
                width: 5,
                height: 5,
                decoration: BoxDecoration(color: c.ink, shape: BoxShape.circle),
              ),
              const SizedBox(width: 4),
            ],
            Text(
              title,
              style: PulsarFonts.monoStyle(
                size: 12,
                weight: FontWeight.w600,
                color: isArmed ? c.ink : c.star,
              ),
            ),
          ],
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
    return Tooltip(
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
              size: 15,
              color: _holding ? c.ink : c.star,
            ),
          ),
        ),
      ),
    );
  }
}
