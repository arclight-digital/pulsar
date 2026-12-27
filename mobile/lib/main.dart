import 'dart:async';
import 'package:app_links/app_links.dart';
import 'package:material_ui/material_ui.dart';
import 'ssh/phone_pairing.dart';
import 'state/app_state.dart';
import 'theme/pulsar_theme.dart';
import 'views/home_screen.dart';
import 'views/toast_host.dart';

void main() {
  WidgetsFlutterBinding.ensureInitialized();
  runApp(const PulsarAgentsApp());
}

class PulsarAgentsApp extends StatefulWidget {
  const PulsarAgentsApp({super.key});

  @override
  State<PulsarAgentsApp> createState() => _PulsarAgentsAppState();
}

class _PulsarAgentsAppState extends State<PulsarAgentsApp>
    with WidgetsBindingObserver {
  final _appState = AppState();
  final _appLinks = AppLinks();
  StreamSubscription<Uri>? _linkSub;
  String? _pendingPairCode;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _appState.init();
    _initDeepLinks();
  }

  Future<void> _initDeepLinks() async {
    try {
      final initial = await _appLinks.getInitialLink();
      if (initial != null) _handleUri(initial);
    } catch (_) {}
    _linkSub = _appLinks.uriLinkStream.listen(_handleUri, onError: (_) {});
  }

  void _handleUri(Uri uri) {
    if (uri.scheme != PairingCode.scheme) return;
    if (mounted) {
      setState(() => _pendingPairCode = uri.toString());
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) {
      _appState.refresh(silent: true);
      _appState.terminalPool.reconnectActiveIfDisconnected();
      _appState.startPolling();
    } else if (state == AppLifecycleState.paused ||
        state == AppLifecycleState.inactive) {
      _appState.stopPolling();
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _linkSub?.cancel();
    _appState.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: _appState,
      builder: (context, _) {
        return MaterialApp(
          title: 'Pulsar Agents',
          debugShowCheckedModeBanner: false,
          themeMode: _appState.effectiveThemeMode,
          theme: PulsarTheme.build(Brightness.light, themeId: _appState.themeId),
          darkTheme: PulsarTheme.build(Brightness.dark, themeId: _appState.themeId),
          builder: (context, child) => PulsarToastHost(
            appState: _appState,
            child: child!,
          ),
          home: HomeScreen(
            appState: _appState,
            pendingPairCode: _pendingPairCode,
            onConsumedPairCode: () {
              if (mounted) setState(() => _pendingPairCode = null);
            },
          ),
        );
      },
    );
  }
}
