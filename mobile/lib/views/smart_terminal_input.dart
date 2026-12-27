import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

/// Result of translating one OS IME [TextEditingValue] update into live
/// terminal keystrokes.
@immutable
class SmartInputDelta {
  /// Raw terminal escape/text sequence to write to the PTY in one packet
  /// (e.g. backspaces, arrows, replacement text, or `\r`).
  final String output;

  /// Multi-line clipboard insertion from the OS keyboard that should be
  /// wrapped in bracketed paste instead of turning internal `\n` into `\r`.
  final String? multiLinePaste;

  /// Whether the IME update should be pushed back to the OS connection (for
  /// example after consuming a sentinel backspace, submitting a line, or
  /// resetting in raw mode).
  final TextEditingValue? resyncValue;

  /// Whether a sticky Ctrl or Alt modifier should wrap [output] instead of
  /// sending it verbatim.
  final bool applyArmedModifiers;

  const SmartInputDelta({
    this.output = '',
    this.multiLinePaste,
    this.resyncValue,
    this.applyArmedModifiers = false,
  });

  bool get hasTerminalData =>
      output.isNotEmpty || (multiLinePaste != null && multiLinePaste!.isNotEmpty);
}

/// Invisible shadow IME buffer that keeps the OS soft keyboard's text state
/// intact across a prompt line so iOS/Android autocorrect, predictive
/// suggestions, swipe typing, and dictation revisions work live while every
/// change streams immediately to the remote TUI prompt.
///
/// The buffer starts with a two-space [sentinel] (`'  '`) so pressing
/// Backspace on an empty line still fires an IME edit and deletes older
/// TUI-owned text.
class SmartInputBuffer {
  static const String sentinel = '  ';
  static const TextEditingValue initialEditingValue = TextEditingValue(
    text: sentinel,
    selection: TextSelection.collapsed(offset: sentinel.length),
  );

  static const String _del = '\x7F';
  static const String _arrowLeft = '\x1B[D';
  static const String _arrowRight = '\x1B[C';

  /// Current user-typed text (without [sentinel]) mirrored in the TUI prompt.
  String _text = '';

  /// Grapheme-cluster cursor offset within [_text].
  int _cursor = 0;

  /// Last [TextEditingValue] known by the OS text connection.
  TextEditingValue _editingValue = initialEditingValue;

  String get text => _text;
  int get cursor => _cursor;
  TextEditingValue get editingValue => _editingValue;

  /// Clears the mirrored prompt line back to [initialEditingValue]. Call
  /// whenever the TUI's own prompt state may have moved (Return, Esc, Tab,
  /// arrows, Ctrl/Alt chords, paste, focus loss, or session switch).
  TextEditingValue reset() {
    _text = '';
    _cursor = 0;
    _editingValue = initialEditingValue;
    return initialEditingValue;
  }

  /// Computes the minimal terminal keystrokes for an incoming OS IME [value].
  ///
  /// When [smartMode] is `false`, behaves like raw character-by-character
  /// terminal input (resyncing back to [initialEditingValue] once composition
  /// ends) while still supporting sentinel backspace and multi-line paste.
  SmartInputDelta apply(
    TextEditingValue value, {
    required bool smartMode,
    bool ctrlArmed = false,
    bool altArmed = false,
  }) {
    final raw = value.text;
    final isComposing = !value.composing.isCollapsed;

    // 1. Backspace into the leading sentinel when no user text is buffered:
    // emit one DEL per consumed sentinel space and re-pad immediately.
    if (_text.isEmpty &&
        raw.length < sentinel.length &&
        sentinel.startsWith(raw)) {
      final deleted = sentinel.length - raw.length;
      final resync = reset();
      return SmartInputDelta(
        output: _del * deleted,
        resyncValue: resync,
        applyArmedModifiers: ctrlArmed || altArmed,
      );
    }

    // 2. Strip sentinel prefix safely (even if an aggressive IME dropped it).
    final (nextText, prefixLen, sentinelIntact) = _stripSentinel(raw);
    final nextChars = nextText.characters.toList(growable: false);
    final rawCursorOffset = value.selection.isValid
        ? (value.selection.extentOffset - prefixLen).clamp(0, nextText.length)
        : nextText.length;
    final nextCursor = _graphemeIndexForUtf16Offset(nextText, rawCursorOffset);

    // 3. When sticky Ctrl or Alt is armed on the accessory bar, pass the
    // single inserted key or newline straight to modifier handling and reset.
    if (ctrlArmed || altArmed) {
      final prevChars = _text.characters.toList(growable: false);
      final inserted = _extractInsertedSuffix(prevChars, nextChars);
      final resync = reset();
      if (inserted.isEmpty) {
        // User hit Backspace while a modifier was armed.
        if (nextChars.length < prevChars.length) {
          return SmartInputDelta(
            output: _del * (prevChars.length - nextChars.length),
            resyncValue: resync,
          );
        }
        return SmartInputDelta(resyncValue: resync);
      }
      return SmartInputDelta(
        output: inserted,
        resyncValue: resync,
        applyArmedModifiers: true,
      );
    }

    // 4. Compute minimal grapheme diff from (_text, _cursor) to
    // (nextText, nextCursor).
    final prevChars = _text.characters.toList(growable: false);
    final atEndBoth =
        _cursor == prevChars.length && nextCursor == nextChars.length;

    var prefix = 0;
    final minLen =
        prevChars.length < nextChars.length ? prevChars.length : nextChars.length;
    while (prefix < minLen && prevChars[prefix] == nextChars[prefix]) {
      prefix += 1;
    }

    // When the cursor stays at the end (typing, autocorrect, swipe, dictation),
    // rewriting from the common prefix with DEL uses 3x fewer bytes than
    // Left/Right arrow round-trips and never depends on TUI line-wrap behavior.
    var suffix = 0;
    if (!atEndBoth) {
      final maxSuffix = minLen - prefix;
      while (suffix < maxSuffix &&
          prevChars[prevChars.length - 1 - suffix] ==
              nextChars[nextChars.length - 1 - suffix]) {
        suffix += 1;
      }
    }

    final deletedCount = prevChars.length - prefix - suffix;
    final insertedChars = nextChars.sublist(prefix, nextChars.length - suffix);
    final inserted = insertedChars.join();

    // 5. Handle newlines inside inserted text:
    // - A single trailing newline (e.g. "\n" or autocorrected "the\n") submits
    //   via CR and resets the shadow buffer for the next prompt.
    // - Multi-line clipboard insertions (internal newlines) go via bracketed
    //   paste so they don't submit each line individually.
    if (inserted.contains('\n') || inserted.contains('\r')) {
      final normalized =
          inserted.replaceAll('\r\n', '\n').replaceAll('\r', '\n');
      final firstNl = normalized.indexOf('\n');
      final isSingleTrailingNewline =
          firstNl == normalized.length - 1 && firstNl >= 0;

      final editEnd = prevChars.length - suffix;
      final prefixBuf = StringBuffer();
      _writeCursorMove(prefixBuf, editEnd - _cursor);
      if (deletedCount > 0) {
        prefixBuf.write(_del * deletedCount);
      }

      final resync = reset();
      if (isSingleTrailingNewline) {
        final beforeNewline = normalized.substring(0, normalized.length - 1);
        prefixBuf.write(beforeNewline);
        prefixBuf.write('\r');
        return SmartInputDelta(
          output: prefixBuf.toString(),
          resyncValue: resync,
        );
      }

      return SmartInputDelta(
        output: prefixBuf.toString(),
        multiLinePaste: normalized,
        resyncValue: resync,
      );
    }

    // 6. Regular text edit or cursor-only movement (e.g. iOS spacebar drag).
    // Track the exact cursor position in the remote TUI after emitting `out`.
    final out = StringBuffer();
    var resolvedCursor = _cursor;
    if (deletedCount == 0 && inserted.isEmpty) {
      if (value.selection.isCollapsed && nextCursor != _cursor) {
        _writeCursorMove(out, nextCursor - _cursor);
        resolvedCursor = nextCursor;
      }
    } else {
      final editEnd = prevChars.length - suffix;
      _writeCursorMove(out, editEnd - _cursor);
      if (deletedCount > 0) {
        out.write(_del * deletedCount);
      }
      if (inserted.isNotEmpty) {
        out.write(inserted);
      }
      final afterEditCursor = prefix + insertedChars.length;
      if (value.selection.isCollapsed) {
        _writeCursorMove(out, nextCursor - afterEditCursor);
        resolvedCursor = nextCursor;
      } else {
        resolvedCursor = afterEditCursor;
      }
    }

    // 7. Update state & decide whether to resync OS editing value.
    // Never interrupt an active IME composition with setEditingState.
    if (!smartMode) {
      if (isComposing) {
        _text = nextText;
        _cursor = resolvedCursor;
        _editingValue = value;
        return SmartInputDelta(output: out.toString());
      }
      final resync = reset();
      return SmartInputDelta(
        output: out.toString(),
        resyncValue: resync,
      );
    }

    _text = nextText;
    _cursor = resolvedCursor;
    if (!sentinelIntact && !isComposing) {
      final padded = _paddedValue(nextText, value.selection, prefixLen);
      _editingValue = padded;
      return SmartInputDelta(
        output: out.toString(),
        resyncValue: padded,
      );
    }

    _editingValue = value;
    return SmartInputDelta(output: out.toString());
  }

  static (String text, int strippedLen, bool sentinelIntact) _stripSentinel(
    String raw,
  ) {
    if (raw.startsWith(sentinel)) {
      return (raw.substring(sentinel.length), sentinel.length, true);
    }
    if (raw.startsWith(' ')) {
      return (raw.substring(1), 1, false);
    }
    return (raw, 0, false);
  }

  static TextEditingValue _paddedValue(
    String userText,
    TextSelection selection,
    int oldPrefixLen,
  ) {
    final paddedText = '$sentinel$userText';
    final base = selection.isValid
        ? (selection.baseOffset - oldPrefixLen + sentinel.length)
            .clamp(sentinel.length, paddedText.length)
        : paddedText.length;
    final extent = selection.isValid
        ? (selection.extentOffset - oldPrefixLen + sentinel.length)
            .clamp(sentinel.length, paddedText.length)
        : paddedText.length;
    return TextEditingValue(
      text: paddedText,
      selection: TextSelection(baseOffset: base, extentOffset: extent),
    );
  }

  static String _extractInsertedSuffix(
    List<String> prevChars,
    List<String> nextChars,
  ) {
    var prefix = 0;
    final minLen =
        prevChars.length < nextChars.length ? prevChars.length : nextChars.length;
    while (prefix < minLen && prevChars[prefix] == nextChars[prefix]) {
      prefix += 1;
    }
    var suffix = 0;
    final maxSuffix = minLen - prefix;
    while (suffix < maxSuffix &&
        prevChars[prevChars.length - 1 - suffix] ==
            nextChars[nextChars.length - 1 - suffix]) {
      suffix += 1;
    }
    return nextChars.sublist(prefix, nextChars.length - suffix).join();
  }

  static void _writeCursorMove(StringBuffer buf, int delta) {
    if (delta < 0) {
      buf.write(_arrowLeft * (-delta));
    } else if (delta > 0) {
      buf.write(_arrowRight * delta);
    }
  }

  static int _graphemeIndexForUtf16Offset(String text, int utf16Offset) {
    final clamped = utf16Offset.clamp(0, text.length);
    if (clamped == 0) return 0;
    if (clamped == text.length) return text.characters.length;
    var utf16 = 0;
    var count = 0;
    for (final ch in text.characters) {
      if (utf16 >= clamped) break;
      utf16 += ch.length;
      count += 1;
    }
    return count;
  }
}

/// Zero-footprint [TextInputClient] wrapper that owns the soft-keyboard
/// connection for `TerminalView(hardwareKeyboardOnly: true)` so native mobile
/// autocorrect, suggestions, swipe typing, and dictation stream live into the
/// remote TUI without hiding or duplicating the terminal prompt.
class SmartTerminalInput extends StatefulWidget {
  final Widget child;
  final FocusNode focusNode;
  final bool smartMode;
  final bool readOnly;
  final Brightness keyboardAppearance;
  final bool Function() isCtrlArmed;
  final bool Function() isAltArmed;
  final void Function(String data, {required bool applyArmedModifiers})
      onTerminalData;
  final void Function(String text) onMultiLinePaste;
  final VoidCallback? onScrollToBottom;

  const SmartTerminalInput({
    super.key,
    required this.child,
    required this.focusNode,
    required this.smartMode,
    required this.isCtrlArmed,
    required this.isAltArmed,
    required this.onTerminalData,
    required this.onMultiLinePaste,
    this.readOnly = false,
    this.keyboardAppearance = Brightness.dark,
    this.onScrollToBottom,
  });

  @override
  State<SmartTerminalInput> createState() => SmartTerminalInputState();
}

class SmartTerminalInputState extends State<SmartTerminalInput>
    with TextInputClient {
  final SmartInputBuffer _buffer = SmartInputBuffer();
  TextInputConnection? _connection;

  bool get hasInputConnection => _connection != null && _connection!.attached;

  @override
  void initState() {
    super.initState();
    widget.focusNode.addListener(_onFocusChange);
    if (widget.focusNode.hasFocus && !widget.readOnly) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && widget.focusNode.hasFocus) {
          _openInputConnection();
        }
      });
    }
  }

  @override
  void didUpdateWidget(covariant SmartTerminalInput oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.focusNode != widget.focusNode) {
      oldWidget.focusNode.removeListener(_onFocusChange);
      widget.focusNode.addListener(_onFocusChange);
      resetBuffer();
      if (widget.focusNode.hasFocus) {
        _openInputConnection();
      } else {
        _closeInputConnection();
      }
      return;
    }

    if (widget.readOnly) {
      _closeInputConnection();
      return;
    }

    if (oldWidget.smartMode != widget.smartMode ||
        oldWidget.keyboardAppearance != widget.keyboardAppearance) {
      resetBuffer();
      if (hasInputConnection) {
        _reattachInputConnection();
      }
    } else if (oldWidget.readOnly && widget.focusNode.hasFocus) {
      _openInputConnection();
    }
  }

  @override
  void dispose() {
    widget.focusNode.removeListener(_onFocusChange);
    _closeInputConnection();
    super.dispose();
  }

  void requestKeyboard() {
    if (widget.readOnly) return;
    if (widget.focusNode.hasFocus) {
      _openInputConnection();
    } else {
      widget.focusNode.requestFocus();
    }
  }

  void closeKeyboard() {
    _closeInputConnection();
  }

  /// Resets the shadow buffer back to the empty sentinel state and syncs the
  /// open OS connection if it holds non-initial text.
  void resetBuffer() {
    final neededSync = _buffer.editingValue != SmartInputBuffer.initialEditingValue;
    final resync = _buffer.reset();
    if (neededSync && hasInputConnection) {
      _connection!.setEditingState(resync);
    }
  }

  void _onFocusChange() {
    if (widget.focusNode.hasFocus) {
      widget.focusNode.consumeKeyboardToken();
      _openInputConnection();
    } else {
      _closeInputConnection();
    }
  }

  TextInputConfiguration _buildConfig() {
    return TextInputConfiguration(
      viewId: View.maybeOf(context)?.viewId,
      inputType: TextInputType.multiline,
      inputAction: TextInputAction.newline,
      keyboardAppearance: widget.keyboardAppearance,
      autocorrect: widget.smartMode,
      enableSuggestions: widget.smartMode,
      enableIMEPersonalizedLearning: widget.smartMode,
      smartDashesType: SmartDashesType.disabled,
      smartQuotesType: SmartQuotesType.disabled,
      textCapitalization: TextCapitalization.none,
      enableInlinePrediction: false,
    );
  }

  void _openInputConnection() {
    if (widget.readOnly) return;
    if (hasInputConnection) {
      _connection!.show();
      return;
    }
    final initial = _buffer.reset();
    _connection = TextInput.attach(this, _buildConfig());
    _connection!.show();
    _connection!.setEditingState(initial);
  }

  void _reattachInputConnection() {
    _connection?.close();
    _connection = null;
    if (widget.focusNode.hasFocus && !widget.readOnly) {
      _openInputConnection();
    }
  }

  void _closeInputConnection() {
    _buffer.reset();
    if (_connection != null && _connection!.attached) {
      _connection!.close();
    }
    _connection = null;
  }

  @override
  TextEditingValue? get currentTextEditingValue => _buffer.editingValue;

  @override
  AutofillScope? get currentAutofillScope => null;

  @override
  void updateEditingValue(TextEditingValue value) {
    final delta = _buffer.apply(
      value,
      smartMode: widget.smartMode,
      ctrlArmed: widget.isCtrlArmed(),
      altArmed: widget.isAltArmed(),
    );

    if (delta.output.isNotEmpty) {
      widget.onScrollToBottom?.call();
      widget.onTerminalData(
        delta.output,
        applyArmedModifiers: delta.applyArmedModifiers,
      );
    }
    if (delta.multiLinePaste != null && delta.multiLinePaste!.isNotEmpty) {
      widget.onScrollToBottom?.call();
      widget.onMultiLinePaste(delta.multiLinePaste!);
    }
    if (delta.resyncValue != null && hasInputConnection) {
      _connection!.setEditingState(delta.resyncValue!);
    }
  }

  @override
  void performAction(TextInputAction action) {
    // With inputType=multiline and inputAction=newline, iOS/Android deliver
    // Return as '\n' in updateEditingValue. Only treat explicit submit actions
    // here so Android never double-submits on TextInputAction.newline.
    if (action == TextInputAction.done ||
        action == TextInputAction.send ||
        action == TextInputAction.go) {
      final resync = _buffer.reset();
      if (hasInputConnection) {
        _connection!.setEditingState(resync);
      }
      widget.onScrollToBottom?.call();
      widget.onTerminalData('\r', applyArmedModifiers: widget.isAltArmed());
    }
  }

  @override
  void connectionClosed() {
    _buffer.reset();
    _connection = null;
  }

  @override
  void performPrivateCommand(String action, Map<String, dynamic> data) {}

  @override
  void showAutocorrectionPromptRect(int start, int end) {}

  @override
  void updateFloatingCursor(RawFloatingCursorPoint point) {}

  @override
  Widget build(BuildContext context) => widget.child;
}
