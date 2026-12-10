import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';
import 'package:flutter/material.dart';
import 'package:xterm/xterm.dart';
import '../ssh/pulsar_client.dart';
import '../state/app_state.dart';
import '../theme/pulsar_theme.dart';
import 'terminal_accessory_bar.dart';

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

  Future<void> connect(PulsarTransport transport, String sessionName) async {
    if (_connecting || _disposed) return;
    _connecting = true;
    _setStatus(TerminalConnectionStatus.connecting);
    try {
      await disconnect(resetStatus: false);
      final stream = await transport.attachTerminal(
        session: sessionName,
        cols: _cols.clamp(40, 400),
        rows: _rows.clamp(12, 200),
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
  final PulsarTransport transport;
  final String sessionName;

  const PulsarTerminalPane({
    super.key,
    required this.appState,
    required this.transport,
    required this.sessionName,
  });

  @override
  State<PulsarTerminalPane> createState() => _PulsarTerminalPaneState();
}

class _PulsarTerminalPaneState extends State<PulsarTerminalPane>
    with WidgetsBindingObserver {
  late final TerminalControllerBridge _bridge;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _bridge = TerminalControllerBridge();
    _bridge.addListener(_onBridgeChange);
    widget.appState.addListener(_deliverPendingPaste);
    _bridge.connect(widget.transport, widget.sessionName);
  }

  void _onBridgeChange() {
    if (_bridge.status == TerminalConnectionStatus.connected) {
      _deliverPendingPaste();
    }
  }

  void _deliverPendingPaste() {
    if (_bridge.status != TerminalConnectionStatus.connected) return;
    final pending = widget.appState.consumeTerminalPaste(widget.sessionName);
    if (pending != null && pending.isNotEmpty) {
      _bridge.sendPaste(pending);
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed &&
        _bridge.status == TerminalConnectionStatus.disconnected) {
      _bridge.connect(widget.transport, widget.sessionName);
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    widget.appState.removeListener(_deliverPendingPaste);
    _bridge.removeListener(_onBridgeChange);
    _bridge.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return ColoredBox(
      color: PulsarColors.terminalBackground,
      child: Column(
        children: [
          Expanded(
            child: Stack(
              children: [
                ListenableBuilder(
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
                        horizontal: 6,
                        vertical: 4,
                      ),
                    );
                  },
                ),
                Positioned(
                  top: 10,
                  right: 10,
                  child: ListenableBuilder(
                    listenable: _bridge,
                    builder: (context, _) => _connectionPill(context),
                  ),
                ),
              ],
            ),
          ),
          TerminalAccessoryBar(
            sessionName: widget.sessionName,
            bridge: _bridge,
            appState: widget.appState,
          ),
        ],
      ),
    );
  }

  Widget _connectionPill(BuildContext context) {
    const c = PulsarColors.dark;
    switch (_bridge.status) {
      case TerminalConnectionStatus.connected:
        return const SizedBox.shrink();
      case TerminalConnectionStatus.connecting:
        return PulsarGlass(
          borderRadius: 999,
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              const SizedBox(
                width: 11,
                height: 11,
                child: CircularProgressIndicator(strokeWidth: 1.6),
              ),
              const SizedBox(width: 7),
              Text(
                'Attaching',
                style: PulsarFonts.monoStyle(size: 11, color: c.star),
              ),
            ],
          ),
        );
      case TerminalConnectionStatus.disconnected:
        return GestureDetector(
          onTap: () {
            PulsarHaptics.tap();
            _bridge.connect(widget.transport, widget.sessionName);
          },
          child: PulsarGlass(
            borderRadius: 999,
            tint: c.orange.withValues(alpha: 0.24),
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                Container(
                  width: 7,
                  height: 7,
                  decoration: BoxDecoration(color: c.orange, shape: BoxShape.circle),
                ),
                const SizedBox(width: 6),
                Text(
                  'Disconnected · Tap to reconnect',
                  style: PulsarFonts.monoStyle(
                    size: 11,
                    weight: FontWeight.w500,
                    color: c.star,
                  ),
                ),
              ],
            ),
          ),
        );
    }
  }
}
