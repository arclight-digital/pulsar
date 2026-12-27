import 'dart:async';
import 'dart:convert';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:xterm/xterm.dart';
import '../models/pulsar_models.dart';
import '../ssh/pulsar_client.dart';
import '../state/app_state.dart';
import '../theme/pulsar_theme.dart';
import 'smart_terminal_input.dart';
import 'terminal_accessory_bar.dart';
import 'terminal_status_bar.dart';

enum TerminalConnectionStatus { connecting, connected, disconnected }

enum TerminalArrow { up, down, left, right }

/// xterm's own paste (a hardware keyboard's shortcut) wraps the text without
/// cleaning it, or sends it bare, so it goes through the bridge instead.
class _PasteGuardedTerminal extends Terminal {
  void Function(String text)? onPaste;

  _PasteGuardedTerminal({super.maxLines});

  @override
  void paste(String text) => onPaste?.call(text);
}

class _TerminalSink implements Sink<String> {
  final Terminal terminal;

  _TerminalSink(this.terminal);

  @override
  void add(String data) => terminal.write(data);

  @override
  void close() {}
}

/// What to send for pasted [text]: no control characters but tab and newline,
/// and more than one line in bracketed paste. The text can come from another
/// agent. An end-of-paste sequence or a carriage return left in it would
/// submit what follows as the user's own prompt.
String terminalPastePayload(String text) {
  final clean = text
      .replaceAll('\r\n', '\n')
      .replaceAll('\r', '\n')
      .replaceAll(RegExp(r'[\x00-\x08\x0B-\x1F\x7F-\x9F]'), '');
  return clean.contains('\n') ? '\x1B[200~$clean\x1B[201~' : clean;
}

/// Bridges `package:xterm` with `PulsarTransport.attachTerminal`, managing
/// sticky Ctrl/Alt modifiers, bracketed paste, remote tmux/SGR scrolling,
/// resizing, and keyboard focus.
class TerminalControllerBridge extends ChangeNotifier {
  static const String wheelKeyUp = '\x1B[9001~';
  static const String wheelKeyDown = '\x1B[9002~';
  static const String wheelKeyCancel = '\x1B[9003~';

  final Terminal terminal;
  final FocusNode focusNode = FocusNode();

  TerminalConnectionStatus _status = TerminalConnectionStatus.connecting;
  bool _ctrlArmed = false;
  bool _altArmed = false;
  bool _scrolledBack = false;
  bool _connecting = false;
  int _streamSeq = 0;
  bool _disposed = false;
  TerminalStreamHandle? _handle;
  int _cols = 80;
  int _rows = 24;

  VoidCallback? _onRequestKeyboard;
  VoidCallback? _onCloseKeyboard;
  VoidCallback? _onResetInputBuffer;

  TerminalControllerBridge()
      : terminal = _PasteGuardedTerminal(maxLines: 5000) {
    (terminal as _PasteGuardedTerminal).onPaste = sendPaste;
    focusNode.addListener(_onFocusChanged);
    terminal.onOutput = _handleTerminalOutput;
    terminal.onResize = (w, h, _, __) {
      _cols = w;
      _rows = h;
      _handle?.resize(w, h);
    };
  }

  TerminalConnectionStatus get status => _status;
  bool get ctrlArmed => _ctrlArmed;
  bool get altArmed => _altArmed;
  bool get hasFocus => focusNode.hasFocus;
  bool get scrolledBack => _scrolledBack;
  int get cols => _cols;
  int get rows => _rows;

  void attachKeyboardHandlers({
    VoidCallback? onRequestKeyboard,
    VoidCallback? onCloseKeyboard,
    VoidCallback? onResetInputBuffer,
  }) {
    _onRequestKeyboard = onRequestKeyboard;
    _onCloseKeyboard = onCloseKeyboard;
    _onResetInputBuffer = onResetInputBuffer;
  }

  void resetInputBuffer() {
    _onResetInputBuffer?.call();
  }

  void _onFocusChanged() {
    if (!_disposed) notifyListeners();
  }

  Future<void> connect(
    PulsarTransport transport,
    String sessionName, {
    String? viewTag,
  }) {
    return _open(
      'connection failed',
      (cols, rows, onOutput, onClose) => transport.attachTerminal(
        session: sessionName,
        cols: cols,
        rows: rows,
        viewTag: viewTag,
        onOutput: onOutput,
        onClose: onClose,
      ),
    );
  }

  Future<void> connectShell(PulsarTransport transport, String directory) {
    return _open(
      'shell failed',
      (cols, rows, onOutput, onClose) => transport.openShell(
        directory: directory,
        cols: cols,
        rows: rows,
        onOutput: onOutput,
        onClose: onClose,
      ),
    );
  }

  Future<void> _open(
    String failure,
    Future<TerminalStreamHandle> Function(
      int cols,
      int rows,
      void Function(Uint8List) onOutput,
      void Function() onClose,
    ) open,
  ) async {
    if (_connecting || _disposed) return;
    _connecting = true;
    _setStatus(TerminalConnectionStatus.connecting);
    // A stream that was replaced can still answer: only the newest one counts.
    final stream = ++_streamSeq;
    var closed = false;
    // One decoder for the whole stream, because a packet can end in the
    // middle of a character.
    final decoder = const Utf8Decoder(allowMalformed: true)
        .startChunkedConversion(_TerminalSink(terminal));
    try {
      await disconnect(resetStatus: false);
      final initialCols = _cols.clamp(20, 400);
      final initialRows = _rows.clamp(6, 200);
      final handle = await open(
        initialCols,
        initialRows,
        (bytes) {
          if (_disposed || stream != _streamSeq) return;
          decoder.add(bytes);
        },
        () {
          if (_disposed || stream != _streamSeq) return;
          closed = true;
          _setStatus(TerminalConnectionStatus.disconnected);
        },
      );
      if (_disposed) {
        await handle.close();
        return;
      }
      _handle = handle;
      final curCols = _cols.clamp(20, 400);
      final curRows = _rows.clamp(6, 200);
      if (curCols != initialCols || curRows != initialRows) {
        handle.resize(curCols, curRows);
      }
      _scrolledBack = false;
      _onResetInputBuffer?.call();
      if (!closed) _setStatus(TerminalConnectionStatus.connected);
    } catch (e) {
      if (!_disposed) {
        terminal.write('\r\n[$failure: $e]\r\n');
        _setStatus(TerminalConnectionStatus.disconnected);
      }
    } finally {
      _connecting = false;
    }
  }

  Future<void> disconnect({bool resetStatus = true}) async {
    final h = _handle;
    _handle = null;
    _scrolledBack = false;
    _onResetInputBuffer?.call();
    if (h != null) {
      await h.close();
    }
    if (resetStatus && !_disposed) {
      _setStatus(TerminalConnectionStatus.disconnected);
    }
  }

  void toggleCtrl() {
    _ctrlArmed = !_ctrlArmed;
    if (_ctrlArmed) {
      _altArmed = false;
      _onResetInputBuffer?.call();
    }
    notifyListeners();
  }

  void toggleAlt() {
    _altArmed = !_altArmed;
    if (_altArmed) {
      _ctrlArmed = false;
      _onResetInputBuffer?.call();
    }
    notifyListeners();
  }

  void clearModifiers() {
    if (!_ctrlArmed && !_altArmed) return;
    _ctrlArmed = false;
    _altArmed = false;
    notifyListeners();
  }

  void _sendRawBytes(List<int> bytes) {
    _handle?.send(Uint8List.fromList(bytes));
  }

  void _sendRawString(String s) {
    _handle?.send(Uint8List.fromList(utf8.encode(s)));
  }

  void sendBytes(List<int> bytes) {
    _onResetInputBuffer?.call();
    _sendRawBytes(bytes);
  }

  void sendString(String s) {
    _onResetInputBuffer?.call();
    _sendRawString(s);
  }

  /// Sends live keystrokes generated by [SmartTerminalInput] without resetting
  /// the shadow IME buffer unless armed sticky modifiers consume the input.
  void sendSmartInput(String data, {bool applyArmedModifiers = false}) {
    _leaveScrollbackBeforeInput();
    if (applyArmedModifiers) {
      _applyModifiersAndSend(data);
      return;
    }
    _sendRawString(data);
  }

  /// Sends a multi-line paste originating from the OS keyboard clipboard bar.
  void sendSmartPaste(String text) {
    _leaveScrollbackBeforeInput();
    clearModifiers();
    _sendRawString(terminalPastePayload(text));
  }

  /// Mirrors desktop Pulsar Agents `logic::remote_wheel`: sends both an SGR
  /// wheel report (for fullscreen mouse-tracking agents like Claude Code / agy)
  /// and Pulsar's tmux `pulsar-app` wheel key (for copy-mode scrollback).
  void sendRemoteScroll({required bool up, int lines = 1}) {
    if (lines <= 0 || _handle == null) return;
    final col = (_cols ~/ 2).clamp(1, 999);
    final row = (_rows ~/ 2).clamp(1, 999);
    final button = up ? 64 : 65;
    final wheelKey = up ? wheelKeyUp : wheelKeyDown;
    final one = '\x1B[<$button;$col;${row}M$wheelKey';
    final buf = StringBuffer();
    for (var i = 0; i < lines; i++) {
      buf.write(one);
    }
    _sendRawString(buf.toString());
    if (up && !_scrolledBack) {
      _scrolledBack = true;
      notifyListeners();
    }
  }

  /// Exits tmux copy-mode scrollback and returns to the live prompt.
  void exitScrollback() {
    if (_handle != null) {
      _sendRawString(wheelKeyCancel);
    }
    if (_scrolledBack) {
      _scrolledBack = false;
      notifyListeners();
    }
  }

  void _leaveScrollbackBeforeInput() {
    if (!_scrolledBack) return;
    _scrolledBack = false;
    _sendRawString(wheelKeyCancel);
    notifyListeners();
  }

  void sendKeyWithModifiers(List<int> bytes) {
    _leaveScrollbackBeforeInput();
    if (_altArmed) {
      _altArmed = false;
      notifyListeners();
      sendBytes([0x1B, ...bytes]);
      return;
    }
    clearModifiers();
    sendBytes(bytes);
  }

  void sendArrow(TerminalArrow arrow) {
    _leaveScrollbackBeforeInput();
    // When Option is armed, Left/Right perform word-jump (ESC b / ESC f).
    if (_altArmed) {
      _altArmed = false;
      notifyListeners();
      switch (arrow) {
        case TerminalArrow.left:
          sendBytes([0x1B, 0x62]);
          return;
        case TerminalArrow.right:
          sendBytes([0x1B, 0x66]);
          return;
        case TerminalArrow.up:
          sendBytes([0x1B, 0x5B, 0x31, 0x3B, 0x33, 0x41]);
          return;
        case TerminalArrow.down:
          sendBytes([0x1B, 0x5B, 0x31, 0x3B, 0x33, 0x42]);
          return;
      }
    }
    clearModifiers();
    switch (arrow) {
      case TerminalArrow.up:
        sendBytes([0x1B, 0x5B, 0x41]);
      case TerminalArrow.down:
        sendBytes([0x1B, 0x5B, 0x42]);
      case TerminalArrow.left:
        sendBytes([0x1B, 0x5B, 0x44]);
      case TerminalArrow.right:
        sendBytes([0x1B, 0x5B, 0x43]);
    }
  }

  /// Sends text via bracketed paste when multi-line so agents receive it as one block.
  void sendPaste(String text) {
    _leaveScrollbackBeforeInput();
    clearModifiers();
    sendString(terminalPastePayload(text));
  }

  void showKeyboard() {
    if (_onRequestKeyboard != null) {
      _onRequestKeyboard!();
    } else {
      focusNode.requestFocus();
    }
    SystemChannels.textInput.invokeMethod<void>('TextInput.show');
  }

  void hideKeyboard() {
    _onCloseKeyboard?.call();
    focusNode.unfocus();
    FocusManager.instance.primaryFocus?.unfocus();
    SystemChannels.textInput.invokeMethod<void>('TextInput.hide');
  }

  void _handleTerminalOutput(String data) {
    _leaveScrollbackBeforeInput();
    _onResetInputBuffer?.call();
    _applyModifiersAndSend(data);
  }

  void _applyModifiersAndSend(String data) {
    // iOS/Android soft keyboards in multiline mode emit LF ('\n') on Return.
    // Raw-mode coding-agent TUIs expect CR ('\r') to submit and ESC+CR for a
    // literal newline, while bracketed pastes preserve their internal '\n's.
    if (_altArmed && (data == '\n' || data == '\r' || data == '\r\n')) {
      _altArmed = false;
      notifyListeners();
      _sendRawBytes([0x1B, 0x0D]);
      return;
    }
    final normalized = data.startsWith('\x1B[200~')
        ? data
        : data.replaceAll('\r\n', '\r').replaceAll('\n', '\r');

    final raw = utf8.encode(normalized);
    if (_ctrlArmed && raw.length == 1) {
      final b = raw[0];
      _ctrlArmed = false;
      notifyListeners();
      final upper = (b >= 97 && b <= 122) ? b - 32 : b;
      if (upper >= 64 && upper <= 95) {
        _sendRawBytes([upper & 0x1F]);
        return;
      }
    }
    if (_altArmed && raw.isNotEmpty) {
      _altArmed = false;
      notifyListeners();
      _sendRawBytes([0x1B, ...raw]);
      return;
    }
    _sendRawBytes(raw);
  }

  void _setStatus(TerminalConnectionStatus next) {
    if (_status == next) return;
    _status = next;
    notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _onRequestKeyboard = null;
    _onCloseKeyboard = null;
    _onResetInputBuffer = null;
    _handle?.close();
    _handle = null;
    focusNode.removeListener(_onFocusChanged);
    focusNode.dispose();
    super.dispose();
  }
}

class PulsarTerminalPane extends StatefulWidget {
  final AppState appState;
  final HostConfig host;
  final PulsarSession session;
  final PulsarTransport transport;
  final int unreadMessages;
  final VoidCallback? onOpenChanges;
  final VoidCallback? onOpenInbox;
  final VoidCallback? onToggleShell;
  final bool shellOpen;
  final bool railOpen;
  final int railTab;
  final bool tabletMode;

  /// Optional pooled bridge owned by `AppState.terminalPool`. When supplied,
  /// this pane reuses the live terminal without disconnecting on unmount.
  final TerminalControllerBridge? externalBridge;
  final String? viewTag;
  final VoidCallback? onReconnectExternal;

  const PulsarTerminalPane({
    super.key,
    required this.appState,
    required this.host,
    required this.session,
    required this.transport,
    this.unreadMessages = 0,
    this.onOpenChanges,
    this.onOpenInbox,
    this.onToggleShell,
    this.shellOpen = false,
    this.railOpen = false,
    this.railTab = 0,
    this.tabletMode = false,
    this.externalBridge,
    this.viewTag,
    this.onReconnectExternal,
  });

  @override
  State<PulsarTerminalPane> createState() => _PulsarTerminalPaneState();
}

class _PulsarTerminalPaneState extends State<PulsarTerminalPane>
    with WidgetsBindingObserver {
  final _terminalViewKey = GlobalKey<TerminalViewState>();
  final _smartInputKey = GlobalKey<SmartTerminalInputState>();
  final _terminalController = TerminalController();
  final _scrollController = ScrollController();

  late TerminalControllerBridge _bridge;
  bool _ownsBridge = false;

  // Touch swipe-to-scroll tracking for tmux-backed remote views
  int? _scrollPointerId;
  int _activePointers = 0;
  Offset? _pointerDownPos;
  DateTime? _pointerDownTime;
  bool _scrollGestureActive = false;
  bool _pointerIsLongPress = false;
  bool _hadSelectionAtTapDown = false;
  double _scrollAccumPx = 0.0;

  String get _sessionName => widget.session.name;

  bool get _hasLocalScrollback =>
      _scrollController.hasClients &&
      _scrollController.position.maxScrollExtent > 0.5;

  double get _lineStepPx =>
      (widget.appState.terminalFontSize * 1.35).clamp(14.0, 26.0);

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _attachBridge(widget.externalBridge);
    widget.appState.addListener(_deliverPendingPaste);
  }

  void _attachBridge(TerminalControllerBridge? external) {
    if (external != null) {
      _bridge = external;
      _ownsBridge = false;
      _bridge.addListener(_onBridgeChange);
      if (_bridge.status == TerminalConnectionStatus.connected) {
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (mounted) _deliverPendingPaste();
        });
      }
    } else {
      _bridge = TerminalControllerBridge();
      _ownsBridge = true;
      _bridge.addListener(_onBridgeChange);
      _bridge.connect(widget.transport, _sessionName, viewTag: widget.viewTag);
    }
    _bridge.attachKeyboardHandlers(
      onRequestKeyboard: () => _smartInputKey.currentState?.requestKeyboard(),
      onCloseKeyboard: () => _smartInputKey.currentState?.closeKeyboard(),
      onResetInputBuffer: () => _smartInputKey.currentState?.resetBuffer(),
    );
  }

  @override
  void didUpdateWidget(covariant PulsarTerminalPane oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.externalBridge != widget.externalBridge) {
      _bridge.attachKeyboardHandlers();
      _bridge.removeListener(_onBridgeChange);
      if (_ownsBridge) _bridge.dispose();
      _attachBridge(widget.externalBridge);
    } else if (oldWidget.session.name != widget.session.name ||
        oldWidget.host.id != widget.host.id) {
      _deliverPendingPaste();
    }
  }

  void _onBridgeChange() {
    if (_bridge.status == TerminalConnectionStatus.connected) {
      _deliverPendingPaste();
    }
  }

  void _deliverPendingPaste() {
    if (_bridge.status != TerminalConnectionStatus.connected) return;
    final pending = widget.appState.consumeTerminalPaste(
      _sessionName,
      hostId: widget.host.id,
    );
    if (pending != null && pending.isNotEmpty) {
      _bridge.sendPaste(pending);
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed &&
        _bridge.status == TerminalConnectionStatus.disconnected) {
      if (widget.onReconnectExternal != null) {
        widget.onReconnectExternal!();
      } else {
        _bridge.connect(widget.transport, _sessionName, viewTag: widget.viewTag);
      }
    }
  }

  void _handlePointerDown(PointerDownEvent event) {
    _activePointers += 1;
    if (_activePointers == 1) {
      _hadSelectionAtTapDown = _terminalController.selection != null;
    }
    if (_activePointers == 1 && event.kind == PointerDeviceKind.touch) {
      _scrollPointerId = event.pointer;
      _pointerDownPos = event.position;
      _pointerDownTime = DateTime.now();
      _scrollGestureActive = false;
      _pointerIsLongPress = false;
      _scrollAccumPx = 0.0;
    } else {
      _resetScrollTracking();
    }
  }

  void _handlePointerMove(PointerMoveEvent event) {
    if (event.pointer != _scrollPointerId ||
        _activePointers != 1 ||
        _pointerIsLongPress ||
        _hasLocalScrollback ||
        _terminalController.selection != null) {
      return;
    }

    if (!_scrollGestureActive) {
      final start = _pointerDownPos;
      final downAt = _pointerDownTime;
      if (start == null || downAt == null) return;
      final total = event.position - start;
      if (DateTime.now().difference(downAt).inMilliseconds > 350 &&
          total.distance < 10) {
        _pointerIsLongPress = true;
        return;
      }
      if (total.dy.abs() < 10 || total.dy.abs() <= total.dx.abs() * 1.15) {
        return;
      }
      _scrollGestureActive = true;
      _scrollAccumPx = 0.0;
    }

    _scrollAccumPx += event.delta.dy;
    final step = _lineStepPx;
    if (_scrollAccumPx.abs() >= step) {
      final lines = (_scrollAccumPx.abs() / step).floor();
      // Natural touch scrolling: dragging finger down pulls older history up.
      final up = _scrollAccumPx > 0;
      _scrollAccumPx -= (up ? lines : -lines) * step;
      _bridge.sendRemoteScroll(up: up, lines: lines);
    }
  }

  void _handlePointerUpOrCancel(PointerEvent event) {
    _activePointers = (_activePointers - 1).clamp(0, 16);
    if (event.pointer == _scrollPointerId) {
      _resetScrollTracking();
    }
  }

  void _handlePointerSignal(PointerSignalEvent event) {
    if (event is! PointerScrollEvent || _hasLocalScrollback) return;
    final dy = event.scrollDelta.dy;
    if (dy == 0) return;
    final lines = (dy.abs() / _lineStepPx).round().clamp(1, 8);
    _bridge.sendRemoteScroll(up: dy < 0, lines: lines);
  }

  void _resetScrollTracking() {
    _scrollPointerId = null;
    _pointerDownPos = null;
    _pointerDownTime = null;
    _scrollGestureActive = false;
    _pointerIsLongPress = false;
    _scrollAccumPx = 0.0;
  }

  void _scrollToBottom() {
    if (_scrollController.hasClients) {
      _scrollController.jumpTo(_scrollController.position.maxScrollExtent);
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    widget.appState.removeListener(_deliverPendingPaste);
    _bridge.attachKeyboardHandlers();
    _bridge.removeListener(_onBridgeChange);
    if (_ownsBridge) {
      _bridge.dispose();
    }
    _terminalController.dispose();
    _scrollController.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    return ColoredBox(
      color: c.terminalTheme.background,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Expanded(
            child: Stack(
              fit: StackFit.expand,
              children: [
                Listener(
                  behavior: HitTestBehavior.translucent,
                  onPointerDown: _handlePointerDown,
                  onPointerMove: _handlePointerMove,
                  onPointerUp: _handlePointerUpOrCancel,
                  onPointerCancel: _handlePointerUpOrCancel,
                  onPointerSignal: _handlePointerSignal,
                  child: ListenableBuilder(
                    listenable: widget.appState,
                    builder: (context, _) {
                      return SmartTerminalInput(
                        key: _smartInputKey,
                        focusNode: _bridge.focusNode,
                        smartMode: widget.appState.smartTyping,
                        isCtrlArmed: () => _bridge.ctrlArmed,
                        isAltArmed: () => _bridge.altArmed,
                        onTerminalData: (data, {required applyArmedModifiers}) {
                          _bridge.sendSmartInput(
                            data,
                            applyArmedModifiers: applyArmedModifiers,
                          );
                        },
                        onMultiLinePaste: _bridge.sendSmartPaste,
                        onScrollToBottom: _scrollToBottom,
                        child: TerminalView(
                          _bridge.terminal,
                          key: _terminalViewKey,
                          controller: _terminalController,
                          scrollController: _scrollController,
                          focusNode: _bridge.focusNode,
                          theme: c.terminalTheme,
                          textStyle: TerminalStyle(
                            fontFamily: PulsarFonts.mono,
                            fontSize: widget.appState.terminalFontSize,
                          ),
                          autofocus: false,
                          hardwareKeyboardOnly: true,
                          simulateScroll: false,
                          onTapUp: (_, __) {
                            if (!_scrollGestureActive &&
                                !_hadSelectionAtTapDown) {
                              _smartInputKey.currentState?.requestKeyboard();
                            }
                          },
                          padding: const EdgeInsets.symmetric(
                            horizontal: 8,
                            vertical: 6,
                          ),
                        ),
                      );
                    },
                  ),
                ),
                Positioned(
                  right: 12,
                  bottom: 12,
                  child: ListenableBuilder(
                    listenable: _bridge,
                    builder: (context, _) {
                      if (!_bridge.scrolledBack) return const SizedBox.shrink();
                      return Material(
                        color: Colors.transparent,
                        child: InkWell(
                          key: const ValueKey('terminal-jump-bottom'),
                          borderRadius: BorderRadius.circular(999),
                          onTap: () {
                            PulsarHaptics.selection();
                            _bridge.exitScrollback();
                          },
                          child: Container(
                            padding: const EdgeInsets.symmetric(
                              horizontal: 12,
                              vertical: 7,
                            ),
                            decoration: BoxDecoration(
                              color: c.elevated.withValues(alpha: 0.94),
                              borderRadius: BorderRadius.circular(999),
                              border: Border.all(
                                color: c.accent.withValues(alpha: 0.7),
                              ),
                            ),
                            child: Row(
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                Icon(
                                  Icons.arrow_downward_rounded,
                                  size: 15,
                                  color: c.accent,
                                ),
                                const SizedBox(width: 5),
                                Text(
                                  'Bottom',
                                  style: PulsarFonts.displayStyle(
                                    size: 12,
                                    weight: FontWeight.w600,
                                    color: c.star,
                                  ),
                                ),
                              ],
                            ),
                          ),
                        ),
                      );
                    },
                  ),
                ),
              ],
            ),
          ),
          ListenableBuilder(
            listenable: _bridge,
            builder: (context, _) => TerminalStatusBar(
              host: widget.host,
              session: widget.session,
              connectionStatus: _bridge.status,
              unreadMessages: widget.unreadMessages,
              onReconnect: () {
                if (widget.onReconnectExternal != null) {
                  widget.onReconnectExternal!();
                } else {
                  _bridge.connect(
                    widget.transport,
                    _sessionName,
                    viewTag: widget.viewTag,
                  );
                }
              },
              onOpenChanges: widget.onOpenChanges,
              onOpenInbox: widget.onOpenInbox,
              onToggleShell: widget.onToggleShell,
              shellOpen: widget.shellOpen,
              railOpen: widget.railOpen,
              railTab: widget.railTab,
              tabletMode: widget.tabletMode,
            ),
          ),
          TerminalAccessoryBar(
            bridge: _bridge,
            appState: widget.appState,
            tabletMode: widget.tabletMode,
          ),
        ],
      ),
    );
  }
}
