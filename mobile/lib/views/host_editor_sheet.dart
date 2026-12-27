import 'dart:async';
import 'package:collection/collection.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:mobile_scanner/mobile_scanner.dart';
import '../models/pulsar_models.dart';
import '../ssh/keychain_store.dart';
import '../ssh/openssh_key.dart';
import '../ssh/phone_pairing.dart';
import '../state/app_state.dart';
import '../theme/pulsar_theme.dart';
import '../theme/session_glyph.dart';

class HostEditorSheet extends StatefulWidget {
  final AppState appState;
  final HostConfig? existing;
  final String? initialCode;
  final bool asDialog;

  const HostEditorSheet({
    super.key,
    required this.appState,
    this.existing,
    this.initialCode,
    this.asDialog = false,
  });

  @override
  State<HostEditorSheet> createState() => _HostEditorSheetState();
}

class _HostEditorSheetState extends State<HostEditorSheet> {
  static const _defaultKeyId = 'pulsar-default-ed25519';

  late final TextEditingController _labelCtrl;
  late final TextEditingController _hostCtrl;
  late final TextEditingController _portCtrl;
  late final TextEditingController _userCtrl;

  String _publicKey = '';
  bool _keyUnreadable = false;
  late String? _seenHostKey = widget.existing?.seenHostKey;
  bool _copied = false;
  bool _showManual = false;
  bool _pairing = false;
  String? _pairingMachine;
  String? _pairingError;
  PairingCode? _confirming;

  String get _keyId => widget.existing?.keyId ?? _defaultKeyId;

  @override
  void initState() {
    super.initState();
    final e = widget.existing;
    _labelCtrl = TextEditingController(text: e?.label ?? '');
    _hostCtrl = TextEditingController(text: e?.hostname ?? '');
    _portCtrl = TextEditingController(text: '${e?.port ?? 22}');
    _userCtrl = TextEditingController(text: e?.username ?? '');
    _showManual = e != null;
    _loadPublicKey();

    if (widget.initialCode != null && e == null) {
      try {
        _confirming = PairingCode.parse(widget.initialCode!);
      } catch (err) {
        _pairingError = err.toString();
      }
    }
  }

  Future<void> _loadPublicKey() async {
    try {
      final key = await KeychainStore.openSSHPublicKey(_keyId);
      if (mounted) {
        setState(() {
          _publicKey = key;
          _keyUnreadable = false;
        });
      }
    } catch (_) {
      if (mounted) setState(() => _keyUnreadable = true);
    }
  }

  Future<void> _replaceKey() async {
    PulsarHaptics.tap();
    try {
      await KeychainStore.replaceKeyPair(_keyId);
    } catch (e) {
      widget.appState.showToast(
        'Could not create a new key: ${AppState.describeError(e)}',
        isError: true,
      );
      return;
    }
    await _loadPublicKey();
  }

  @override
  void dispose() {
    _labelCtrl.dispose();
    _hostCtrl.dispose();
    _portCtrl.dispose();
    _userCtrl.dispose();
    super.dispose();
  }

  Future<void> _scanQr() async {
    PulsarHaptics.tap();
    setState(() => _pairingError = null);
    final scanned = await Navigator.of(context).push<String>(
      MaterialPageRoute<String>(
        fullscreenDialog: true,
        builder: (_) => const _PairingScannerScreen(),
      ),
    );
    if (scanned != null && mounted) {
      await _pairFromText(scanned);
    }
  }

  Future<void> _pasteCode() async {
    PulsarHaptics.tap();
    final data = await Clipboard.getData(Clipboard.kTextPlain);
    await _pairFromText(data?.text ?? '');
  }

  Future<void> _pairFromText(String raw) async {
    setState(() => _pairingError = null);
    try {
      final code = PairingCode.parse(raw);
      await _pairCode(code);
    } catch (e) {
      PulsarHaptics.heavy();
      setState(() => _pairingError = e.toString());
    }
  }

  Future<void> _pairCode(PairingCode code) async {
    setState(() {
      _pairing = true;
      _pairingMachine = code.machine;
      _pairingError = null;
      _confirming = null;
    });
    try {
      var host = await PhonePairing.pair(code, keyId: _keyId);
      // Pairing an already-known machine updates it instead of duplicating.
      final existingSame = widget.appState.hosts
          .where((h) => h.hostKey == host.hostKey && h.username == host.username)
          .firstOrNull;
      if (existingSame != null) {
        host = host.copyWith(id: existingSame.id);
      }
      PulsarHaptics.heavy();
      await widget.appState.saveHost(host);
      if (mounted) {
        widget.appState.showToast('Paired with ${host.label}');
        Navigator.of(context).pop();
      }
    } catch (e) {
      PulsarHaptics.heavy();
      if (mounted) setState(() => _pairingError = e.toString());
    } finally {
      if (mounted) {
        setState(() {
          _pairing = false;
          _pairingMachine = null;
        });
      }
    }
  }

  Future<void> _saveManual() async {
    final trimmedHost = _hostCtrl.text.trim();
    final trimmedUser = _userCtrl.text.trim();
    if (trimmedHost.isEmpty || trimmedUser.isEmpty) return;

    final existing = widget.existing;
    final sameMachine = existing != null &&
        (existing.hostname == trimmedHost ||
            existing.otherAddresses.contains(trimmedHost));

    final port = int.tryParse(_portCtrl.text.trim()) ?? 22;
    final config = HostConfig(
      id: existing?.id ?? DateTime.now().microsecondsSinceEpoch.toString(),
      label: _labelCtrl.text.trim().isEmpty ? trimmedHost : _labelCtrl.text.trim(),
      hostname: trimmedHost,
      port: port,
      username: trimmedUser,
      keyId: _keyId,
      hostKey: sameMachine ? existing.hostKey : null,
      seenHostKey: sameMachine && existing.port == port ? _seenHostKey : null,
      otherAddresses: sameMachine
          ? existing.otherAddresses.where((a) => a != trimmedHost).toList()
          : const [],
    );
    PulsarHaptics.heavy();
    await widget.appState.saveHost(config);
    if (mounted) Navigator.of(context).pop();
  }

  Future<void> _confirmDelete() async {
    final existing = widget.existing;
    if (existing == null || existing.isDemo) return;
    final ok = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: Text('Remove ${existing.label}?'),
        content: const Text(
          'This removes the machine from this device. To revoke its SSH access on the machine, remove it under Phones in Agents Preferences or run pulsar machine pair --revoke <name>.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(ctx, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            style: FilledButton.styleFrom(
              backgroundColor: PulsarColors.of(ctx).red,
            ),
            onPressed: () => Navigator.pop(ctx, true),
            child: const Text('Remove'),
          ),
        ],
      ),
    );
    if (ok == true) {
      PulsarHaptics.heavy();
      await widget.appState.deleteHost(existing);
      if (mounted) Navigator.of(context).pop();
    }
  }

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    final isEdit = widget.existing != null;

    Widget buildBody(ScrollController? scrollCtrl) {
      return Container(
        decoration: BoxDecoration(
          color: c.elevated,
          borderRadius: widget.asDialog
              ? BorderRadius.circular(20)
              : const BorderRadius.vertical(top: Radius.circular(24)),
          border: widget.asDialog
              ? Border.all(color: c.border)
              : Border(top: BorderSide(color: c.border)),
        ),
        child: SafeArea(
          top: false,
          bottom: !widget.asDialog,
          child: Column(
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(16, 12, 8, 4),
                child: Row(
                  children: [
                    TextButton(
                      onPressed: () => Navigator.pop(context),
                      child: const Text('Cancel'),
                    ),
                    Expanded(
                      child: Text(
                        isEdit ? 'Edit machine' : 'Add machine',
                        textAlign: TextAlign.center,
                        style: PulsarFonts.displayStyle(size: 17, color: c.star),
                      ),
                    ),
                    if (isEdit || _showManual)
                      TextButton(
                        onPressed: (_hostCtrl.text.trim().isEmpty ||
                                _userCtrl.text.trim().isEmpty)
                            ? null
                            : _saveManual,
                        child: const Text('Save'),
                      )
                    else
                      const SizedBox(width: 64),
                  ],
                ),
              ),
              const Divider(height: 1),
              Expanded(
                child: ListView(
                  controller: scrollCtrl,
                  padding: const EdgeInsets.all(16),
                  children: [
                    if (!isEdit) ...[
                      if (_keyUnreadable) _buildUnreadableKeyCard(c),
                      if (_confirming != null && !_pairing)
                        _buildConfirmCard(c, _confirming!),
                      _buildPairCard(c),
                      const SizedBox(height: 14),
                    ],
                    if (isEdit && _keyUnreadable) _buildUnreadableKeyCard(c),
                    if (isEdit || _showManual)
                      _buildManualForm(c)
                    else
                      Align(
                        alignment: Alignment.centerLeft,
                        child: TextButton(
                          onPressed: () {
                            PulsarHaptics.tap();
                            setState(() => _showManual = true);
                          },
                          child: Text(
                            'Set it up by hand instead',
                            style: TextStyle(color: c.dim),
                          ),
                        ),
                      ),
                    if (isEdit && !widget.existing!.isDemo) ...[
                      const SizedBox(height: 18),
                      OutlinedButton.icon(
                        onPressed: _confirmDelete,
                        icon: Icon(Icons.delete_outline, color: c.red),
                        label: Text(
                          'Remove machine',
                          style: TextStyle(color: c.red),
                        ),
                        style: OutlinedButton.styleFrom(
                          side: BorderSide(color: c.red.withValues(alpha: 0.5)),
                          padding: const EdgeInsets.symmetric(vertical: 12),
                        ),
                      ),
                    ],
                  ],
                ),
              ),
            ],
          ),
        ),
      );
    }

    if (widget.asDialog) {
      return buildBody(null);
    }

    return Padding(
      padding: EdgeInsets.only(bottom: MediaQuery.viewInsetsOf(context).bottom),
      child: DraggableScrollableSheet(
        expand: false,
        initialChildSize: 0.78,
        minChildSize: 0.45,
        maxChildSize: 0.94,
        builder: (context, scrollCtrl) => buildBody(scrollCtrl),
      ),
    );
  }

  Widget _buildUnreadableKeyCard(PulsarColors c) {
    return Container(
      margin: const EdgeInsets.only(bottom: 14),
      padding: const EdgeInsets.all(14),
      decoration: BoxDecoration(
        color: c.redSoft,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: c.red.withValues(alpha: 0.45)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            "This device's SSH key can't be read",
            style: PulsarFonts.displayStyle(size: 14, color: c.star),
          ),
          const SizedBox(height: 6),
          Text(
            'Machines you paired before need pairing again after you create a new key.',
            style: TextStyle(fontSize: 12, color: c.dim),
          ),
          const SizedBox(height: 10),
          OutlinedButton(
            key: const ValueKey('replace-ssh-key'),
            onPressed: _replaceKey,
            child: const Text('Create a new key'),
          ),
        ],
      ),
    );
  }

  Widget _buildSeenHostKey(PulsarColors c) {
    final seen = _seenHostKey;
    return Padding(
      padding: const EdgeInsets.only(bottom: 14),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            seen == null
                ? "The app saves the machine's host key the first time it connects, and won't connect if the key is different later. Make the first connection on a network you trust, or pair with a code, which checks the key the first time too."
                : 'Host key saved on the first connection',
            style: TextStyle(fontSize: 12, color: c.dim),
          ),
          if (seen != null) ...[
            const SizedBox(height: 4),
            SelectableText(
              seen,
              style: PulsarFonts.monoStyle(size: 11, color: c.dim),
            ),
            TextButton(
              key: const ValueKey('forget-host-key'),
              onPressed: () {
                PulsarHaptics.tap();
                setState(() => _seenHostKey = null);
              },
              child: const Text('Forget host key'),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildConfirmCard(PulsarColors c, PairingCode code) {
    return Container(
      margin: const EdgeInsets.only(bottom: 14),
      padding: const EdgeInsets.all(14),
      decoration: BoxDecoration(
        color: c.accentSoft,
        borderRadius: BorderRadius.circular(18),
        border: Border.all(color: c.accent.withValues(alpha: 0.55)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            'Confirm pairing',
            style: PulsarFonts.displayStyle(size: 16, color: c.star),
          ),
          const SizedBox(height: 8),
          Text('Machine: ${code.machine}', style: TextStyle(color: c.star)),
          Text('User: ${code.user}', style: TextStyle(color: c.star)),
          Text(
            'Addresses: ${code.addresses.join(', ')}',
            style: PulsarFonts.monoStyle(size: 11, color: c.peri),
          ),
          const SizedBox(height: 4),
          SelectableText(
            code.hostKeyFingerprint,
            style: PulsarFonts.monoStyle(size: 11, color: c.muted),
          ),
          const SizedBox(height: 10),
          Text(
            "Pair only if you just showed this code with Pair a Phone on your own machine. Anything else, such as a web page or message, could name a machine that isn't yours.",
            style: TextStyle(fontSize: 12, color: c.muted),
          ),
          const SizedBox(height: 12),
          Row(
            children: [
              Expanded(
                child: FilledButton.icon(
                  onPressed: () => _pairCode(code),
                  icon: const Icon(Icons.verified_user, size: 17),
                  label: Text('Pair with ${code.machine}'),
                ),
              ),
              const SizedBox(width: 8),
              OutlinedButton(
                onPressed: () => setState(() => _confirming = null),
                child: const Text("Don't pair"),
              ),
            ],
          ),
        ],
      ),
    );
  }

  Widget _buildPairCard(PulsarColors c) {
    return Container(
      padding: const EdgeInsets.all(14),
      decoration: BoxDecoration(
        color: c.card,
        borderRadius: BorderRadius.circular(18),
        border: Border.all(color: c.border),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            'Pair with a code',
            style: PulsarFonts.displayStyle(size: 15, color: c.star),
          ),
          const SizedBox(height: 10),
          if (_pairing)
            Row(
              children: [
                const SizedBox(
                  width: 18,
                  height: 18,
                  child: CircularProgressIndicator(strokeWidth: 2),
                ),
                const SizedBox(width: 12),
                Text(
                  _pairingMachine != null
                      ? 'Pairing with $_pairingMachine…'
                      : 'Pairing…',
                  style: TextStyle(color: c.star),
                ),
              ],
            )
          else ...[
            FilledButton.icon(
              onPressed: _scanQr,
              icon: const Icon(Icons.qr_code_scanner),
              label: const Text('Scan pairing code'),
              style: FilledButton.styleFrom(
                padding: const EdgeInsets.symmetric(vertical: 12),
              ),
            ),
            const SizedBox(height: 8),
            OutlinedButton.icon(
              onPressed: _pasteCode,
              icon: const Icon(Icons.content_paste_rounded, size: 18),
              label: const Text('Paste pairing code'),
              style: OutlinedButton.styleFrom(
                padding: const EdgeInsets.symmetric(vertical: 11),
              ),
            ),
          ],
          if (_pairingError != null) ...[
            const SizedBox(height: 10),
            Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Icon(Icons.warning_amber_rounded, size: 16, color: c.red),
                const SizedBox(width: 6),
                Expanded(
                  child: Text(
                    _pairingError!,
                    style: TextStyle(fontSize: 12, color: c.red),
                  ),
                ),
              ],
            ),
          ],
          const SizedBox(height: 10),
          Text(
            'On the machine, open Agents → Preferences → Phones → Pair a Phone, or run pulsar machine pair.',
            style: TextStyle(fontSize: 12, color: c.muted),
          ),
        ],
      ),
    );
  }

  Widget _buildManualForm(PulsarColors c) {
    final hostKey = widget.existing?.hostKey;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        TextField(
          controller: _labelCtrl,
          onChanged: (_) => setState(() {}),
          decoration: const InputDecoration(
            labelText: 'Name (e.g. Pi 4 or Desktop)',
            border: OutlineInputBorder(),
          ),
        ),
        const SizedBox(height: 10),
        TextField(
          controller: _hostCtrl,
          autocorrect: false,
          enableSuggestions: false,
          keyboardType: TextInputType.url,
          onChanged: (_) => setState(() {}),
          decoration: const InputDecoration(
            labelText: 'Hostname or Tailscale address',
            border: OutlineInputBorder(),
          ),
        ),
        const SizedBox(height: 10),
        Row(
          children: [
            Expanded(
              flex: 2,
              child: TextField(
                controller: _userCtrl,
                autocorrect: false,
                enableSuggestions: false,
                onChanged: (_) => setState(() {}),
                decoration: const InputDecoration(
                  labelText: 'Username',
                  border: OutlineInputBorder(),
                ),
              ),
            ),
            const SizedBox(width: 10),
            Expanded(
              child: TextField(
                controller: _portCtrl,
                keyboardType: TextInputType.number,
                decoration: const InputDecoration(
                  labelText: 'Port',
                  border: OutlineInputBorder(),
                ),
              ),
            ),
          ],
        ),
        const SizedBox(height: 14),
        if (hostKey == null) _buildSeenHostKey(c),
        if (hostKey != null)
          Container(
            padding: const EdgeInsets.all(14),
            decoration: BoxDecoration(
              color: c.greenSoft,
              borderRadius: BorderRadius.circular(14),
              border: Border.all(color: c.green.withValues(alpha: 0.45)),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Row(
                  children: [
                    Icon(Icons.verified_user, size: 17, color: c.green),
                    const SizedBox(width: 6),
                    Text(
                      'Paired · host key pinned',
                      style: TextStyle(
                        fontWeight: FontWeight.w600,
                        color: c.green,
                      ),
                    ),
                  ],
                ),
                const SizedBox(height: 6),
                SelectableText(
                  OpenSSHKeyCodec.sha256Fingerprint(hostKey),
                  style: PulsarFonts.monoStyle(size: 11, color: c.muted),
                ),
                if (widget.existing!.otherAddresses.isNotEmpty) ...[
                  const SizedBox(height: 6),
                  Text(
                    'Fallback: ${widget.existing!.otherAddresses.join(', ')}',
                    style: PulsarFonts.monoStyle(size: 11, color: c.muted),
                  ),
                ],
              ],
            ),
          )
        else
          Container(
            padding: const EdgeInsets.all(14),
            decoration: BoxDecoration(
              color: c.card,
              borderRadius: BorderRadius.circular(14),
              border: Border.all(color: c.border),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Text(
                  "This device's SSH key",
                  style: PulsarFonts.displayStyle(size: 14, color: c.star),
                ),
                const SizedBox(height: 6),
                SelectableText(
                  _keyUnreadable
                      ? 'No readable key on this device.'
                      : _publicKey.isEmpty
                          ? 'Generating Ed25519 key…'
                          : _publicKey,
                  style: PulsarFonts.monoStyle(size: 11, color: c.muted),
                ),
                const SizedBox(height: 8),
                OutlinedButton.icon(
                  onPressed: _publicKey.isEmpty
                      ? null
                      : () {
                          Clipboard.setData(ClipboardData(text: _publicKey));
                          PulsarHaptics.heavy();
                          setState(() => _copied = true);
                        },
                  icon: Icon(_copied ? Icons.check : Icons.copy, size: 16),
                  label: Text(_copied ? 'Copied' : 'Copy public key'),
                ),
                const SizedBox(height: 6),
                Text(
                  'Add this line to ~/.ssh/authorized_keys on the machine. Pulsar leaves SSH off by default; enable it with sudo systemctl enable --now sshd.',
                  style: TextStyle(fontSize: 11, color: c.muted),
                ),
              ],
            ),
          ),
      ],
    );
  }
}

// MARK: - QR Pairing Camera Scanner (with Pulsar Focus Brackets + Torch)

class _PairingScannerScreen extends StatefulWidget {
  const _PairingScannerScreen();

  @override
  State<_PairingScannerScreen> createState() => _PairingScannerScreenState();
}

class _PairingScannerScreenState extends State<_PairingScannerScreen>
    with WidgetsBindingObserver {
  final _controller = MobileScannerController(
    autoStart: false,
    formats: const [BarcodeFormat.qrCode],
    detectionSpeed: DetectionSpeed.normal,
  );
  StreamSubscription<BarcodeCapture>? _sub;
  bool _done = false;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _sub = _controller.barcodes.listen(_onCapture);
    _controller.start();
  }

  void _onCapture(BarcodeCapture capture) {
    if (_done) return;
    for (final barcode in capture.barcodes) {
      final raw = barcode.rawValue;
      if (raw != null && raw.startsWith('${PairingCode.scheme}://')) {
        _done = true;
        PulsarHaptics.heavy();
        _controller.stop();
        if (mounted) Navigator.of(context).pop(raw);
        return;
      }
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (!_controller.value.isInitialized) return;
    if (state == AppLifecycleState.resumed) {
      _sub = _controller.barcodes.listen(_onCapture);
      _controller.start();
    } else if (state == AppLifecycleState.inactive) {
      _sub?.cancel();
      _sub = null;
      _controller.stop();
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _sub?.cancel();
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    const c = PulsarColors.dark;
    return Scaffold(
      backgroundColor: Colors.black,
      appBar: AppBar(
        backgroundColor: Colors.transparent,
        foregroundColor: Colors.white,
        title: const Text('Scan pairing code'),
        actions: [
          ValueListenableBuilder<MobileScannerState>(
            valueListenable: _controller,
            builder: (_, state, __) {
              final on = state.torchState == TorchState.on;
              return IconButton(
                tooltip: on ? 'Turn off flashlight' : 'Turn on flashlight',
                onPressed: () {
                  PulsarHaptics.tap();
                  _controller.toggleTorch();
                },
                icon: Icon(on ? Icons.flash_on : Icons.flash_off),
              );
            },
          ),
        ],
      ),
      extendBodyBehindAppBar: true,
      body: Stack(
        alignment: Alignment.center,
        children: [
          MobileScanner(
            controller: _controller,
            errorBuilder: (_, error, __) => Center(
              child: Padding(
                padding: const EdgeInsets.all(24),
                child: Text(
                  'Camera unavailable. Copy the code from the machine and use Paste pairing code instead.',
                  textAlign: TextAlign.center,
                  style: TextStyle(color: c.star),
                ),
              ),
            ),
          ),
          const FocusBracketsFrame(size: 236),
          Positioned(
            bottom: 40,
            left: 20,
            right: 20,
            child: SafeArea(
              top: false,
              child: PulsarGlass(
                borderRadius: 20,
                padding: const EdgeInsets.symmetric(horizontal: 18, vertical: 12),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(
                      'Align the pairing QR code',
                      style: PulsarFonts.displayStyle(size: 15, color: c.star),
                    ),
                    const SizedBox(height: 3),
                    Text(
                      'Agents → Preferences → Phones → Pair a Phone',
                      textAlign: TextAlign.center,
                      style: PulsarFonts.monoStyle(size: 11, color: c.muted),
                    ),
                  ],
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }
}
