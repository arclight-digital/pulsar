import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';
import 'package:material_ui/material_ui.dart';
import 'package:xterm/xterm.dart';
import '../models/pulsar_models.dart';
import '../ssh/pulsar_client.dart';
import '../state/app_state.dart';
import '../theme/pulsar_theme.dart';
import 'terminal_accessory_bar.dart';
import 'terminal_status_bar.dart';

enum TerminalConnectionStatus { connecting, connected, disconnected }

enum TerminalArrow { up, down, left, right }

/// Bridges `package:xterm` with `PulsarTransport.attachTerminal`, managing
/// sticky Ctrl/Alt modifiers, bracketed paste, resizing, and keyboard focus.
class TerminalControllerBridge extends ChangeNotifier {
  final Terminal terminal;
  final FocusNode focusNode = FocusNode();

  TerminalConnectionStatus _status = TerminalConnectionStatus.connecting;
  bool _ctrlArmed = false;
  bool _altArmed = false;
  bool _connecting = false;
  bool _disposed = false;
  TerminalStreamHandle? _handle;
  int _cols = 80;
  int _rows = 24;

  TerminalControllerBridge() : terminal = Terminal(maxLines: 5000) {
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

  Future<void> connect(
    PulsarTransport transport,
    String sessionName, {
    String? viewTag,
  }) async {
    if (_connecting || _disposed) return;
    _connecting = true;
    _setStatus(TerminalConnectionStatus.connecting);
    try {
      await disconnect(resetStatus: false);
      final stream = await transport.attachTerminal(
        session: sessionName,
        cols: _cols.clamp(40, 400),
        rows: _rows.clamp(12, 200),
        viewTag: viewTag,
        onOutput: (bytes) {
          if (_disposed) return;
          terminal.write(utf8.decode(bytes, allowMalformed: true));
        },
        onClose: () {
          if (_disposed) return;
          _setStatus(TerminalConnectionStatus.disconnected);
        },
      );
      if (_disposed) {
        await stream.close();
        return;
      }
      _handle = stream;
      _setStatus(TerminalConnectionStatus.connected);
    } catch (e) {
      if (!_disposed) {
        terminal.write('\r\n[connection failed: $e]\r\n');
        _setStatus(TerminalConnectionStatus.disconnected);
      }
    } finally {
      _connecting = false;
    }
  }

  Future<void> connectShell(
    PulsarTransport transport,
    String directory,
  ) async {
    if (_connecting || _disposed) return;
    _connecting = true;
    _setStatus(TerminalConnectionStatus.connecting);
    try {
      await disconnect(resetStatus: false);
      final stream = await transport.openShell(
        directory: directory,
        cols: _cols.clamp(40, 400),
        rows: _rows.clamp(6, 200),
        onOutput: (bytes) {
          if (_disposed) return;
          terminal.write(utf8.decode(bytes, allowMalformed: true));
        },
        onClose: () {
          if (_disposed) return;
          _setStatus(TerminalConnectionStatus.disconnected);
        },
      );
      if (_disposed) {
        await stream.close();
        return;
      }
      _handle = stream;
      _setStatus(TerminalConnectionStatus.connected);
    } catch (e) {
      if (!_disposed) {
        terminal.write('\r\n[shell failed: $e]\r\n');
        _setStatus(TerminalConnectionStatus.disconnected);
      }
    } finally {
      _connecting = false;
    }
  }

  Future<void> disconnect({bool resetStatus = true}) async {
    final h = _handle;
    _handle = null;
    if (h != null) {
      await h.close();
    }
    if (resetStatus && !_disposed) {
      _setStatus(TerminalConnectionStatus.disconnected);
    }
  }

  void toggleCtrl() {
    _ctrlArmed = !_ctrlArmed;
    if (_ctrlArmed) _altArmed = false;
    notifyListeners();
  }

  void toggleAlt() {
    _altArmed = !_altArmed;
    if (_altArmed) _ctrlArmed = false;
    notifyListeners();
  }

  void clearModifiers() {
    if (!_ctrlArmed && !_altArmed) return;
    _ctrlArmed = false;
    _altArmed = false;
    notifyListeners();
  }

  void sendBytes(List<int> bytes) {
    _handle?.send(Uint8List.fromList(bytes));
  }

  void sendString(String s) {
    _handle?.send(Uint8List.fromList(utf8.encode(s)));
  }

  void sendKeyWithModifiers(List<int> bytes) {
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
    clearModifiers();
    final payload = text.contains('\n') ? '\x1B[200~$text\x1B[201~' : text;
    sendString(payload);
  }

  void sendPrompt(String text, {required bool submit}) {
    clearModifiers();
    final body = text.contains('\n') ? '\x1B[200~$text\x1B[201~' : text;
    sendString(submit ? '$body\r' : body);
  }

  void showKeyboard() => focusNode.requestFocus();

  void hideKeyboard() {
    focusNode.unfocus();
    FocusManager.instance.primaryFocus?.unfocus();
  }

  void _handleTerminalOutput(String data) {
    final raw = utf8.encode(data);
    if (_ctrlArmed && raw.length == 1) {
      final b = raw[0];
      _ctrlArmed = false;
      notifyListeners();
      final upper = (b >= 97 && b <= 122) ? b - 32 : b;
      if (upper >= 64 && upper <= 95) {
        sendBytes([upper & 0x1F]);
        return;
      }
    }
    if (_altArmed && raw.isNotEmpty) {
      _altArmed = false;
      notifyListeners();
      sendBytes([0x1B, ...raw]);
      return;
    }
    sendBytes(raw);
  }

  void _setStatus(TerminalConnectionStatus next) {
    if (_status == next) return;
    _status = next;
    notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _handle?.close();
    _handle = null;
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
  late TerminalControllerBridge _bridge;
  bool _ownsBridge = false;

  String get _sessionName => widget.session.name;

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
  }

  @override
  void didUpdateWidget(covariant PulsarTerminalPane oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.externalBridge != widget.externalBridge) {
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

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    widget.appState.removeListener(_deliverPendingPaste);
    _bridge.removeListener(_onBridgeChange);
    if (_ownsBridge) {
      _bridge.dispose();
    }
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return ColoredBox(
      color: PulsarColors.terminalBackground,
      child: Column(
        children: [
          Expanded(
            child: ListenableBuilder(
              listenable: widget.appState,
              builder: (context, _) {
                return TerminalView(
                  _bridge.terminal,
                  focusNode: _bridge.focusNode,
                  theme: PulsarColors.terminalTheme,
                  textStyle: TerminalStyle(
                    fontFamily: PulsarFonts.mono,
                    fontSize: widget.appState.terminalFontSize,
                  ),
                  autofocus: false,
                  deleteDetection: true,
                  padding: const EdgeInsets.symmetric(
                    horizontal: 8,
                    vertical: 6,
                  ),
                );
              },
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
            sessionName: widget.session.displayTitle,
            bridge: _bridge,
            appState: widget.appState,
            tabletMode: widget.tabletMode,
          ),
        ],
      ),
    );
  }
}
