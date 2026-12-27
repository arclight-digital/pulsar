import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';
import 'package:dartssh2/dartssh2.dart';
import '../models/pulsar_models.dart';
import 'keychain_store.dart';
import 'openssh_key.dart';

/// Parsed `pulsar machine pair` QR payload:
/// `pulsar-pair://v1?i=<id>&u=<user>&p=<port>&h=<addr,addr>&n=<machine>&k=<host key>&s=<seed>`
class PairingCode {
  static const scheme = 'pulsar-pair';

  final String id;
  final String user;
  final int port;
  final List<String> addresses;
  final String machine;

  /// Machine's Ed25519 host key as `"ssh-ed25519 AAAA..."`.
  final String hostKey;
  final Uint8List seed;

  const PairingCode._({
    required this.id,
    required this.user,
    required this.port,
    required this.addresses,
    required this.machine,
    required this.hostKey,
    required this.seed,
  });

  String get hostKeyFingerprint => OpenSSHKeyCodec.sha256Fingerprint(hostKey);

  static PairingCode parse(String raw) {
    final trimmed = raw.trim();
    final uri = Uri.tryParse(trimmed);
    if (uri == null || uri.scheme != scheme || uri.host != 'v1') {
      throw const PairingException(PairingErrorKind.notACode);
    }

    String? val(String name) {
      final v = uri.queryParameters[name];
      return (v == null || v.isEmpty) ? null : v;
    }

    final id = val('i');
    final user = val('u');
    final hosts = val('h');
    final keyB64 = val('k');
    final seedB64 = val('s');
    if (id == null ||
        user == null ||
        hosts == null ||
        keyB64 == null ||
        seedB64 == null) {
      throw const PairingException(PairingErrorKind.notACode);
    }

    final keyBlob = OpenSSHKeyCodec.decodeBase64Url(keyB64);
    final seed = OpenSSHKeyCodec.decodeBase64Url(seedB64);
    if (keyBlob == null || seed == null || seed.length != 32) {
      throw const PairingException(PairingErrorKind.notACode);
    }

    final addresses =
        hosts.split(',').map((a) => a.trim()).where((a) => a.isNotEmpty).toList();
    if (addresses.isEmpty) {
      throw const PairingException(PairingErrorKind.notACode);
    }

    return PairingCode._(
      id: id,
      user: user,
      port: int.tryParse(val('p') ?? '') ?? 22,
      addresses: addresses,
      machine: val('n') ?? addresses.first,
      hostKey: 'ssh-ed25519 ${base64Encode(keyBlob)}',
      seed: seed,
    );
  }
}

enum PairingErrorKind { notACode, unreachable, refused, wrongHostKey, changedHostKey }

class PairingException implements Exception {
  final PairingErrorKind kind;
  final String? detail;

  const PairingException(this.kind, [this.detail]);

  String get message {
    switch (kind) {
      case PairingErrorKind.notACode:
        return "That isn't a Pulsar pairing code. Show one on the machine with Pair a Phone, or run pulsar machine pair.";
      case PairingErrorKind.unreachable:
        const base =
            "Couldn't reach the machine at any of its addresses. Check that this device is on the same network or Tailscale.";
        final extra = detail?.trim();
        return (extra == null || extra.isEmpty) ? base : '$base ($extra)';
      case PairingErrorKind.refused:
        return detail ?? 'The machine refused the pairing request.';
      case PairingErrorKind.wrongHostKey:
        return '${detail ?? 'The machine'} answered with a different host key than the one in the code, so nothing was sent. Pair on a network you trust.';
      case PairingErrorKind.changedHostKey:
        return "${detail ?? 'The machine'} answered with a different host key than the one saved, so the app didn't connect. Another device may have that address now. If you reinstalled the machine, pair it again, or use Forget host key under Edit machine.";
    }
  }

  @override
  String toString() => message;
}

abstract final class PhonePairing {
  /// Connects with the code's throwaway Ed25519 key, verifies the pinned host
  /// key before sending anything, registers this device's Keychain/Keystore
  /// public key, and returns the saved `HostConfig`.
  static Future<HostConfig> pair(
    PairingCode code, {
    String keyId = 'pulsar-default-ed25519',
  }) async {
    final throwawayIds = await KeychainStore.sshIdentitiesFromSeed(code.seed);
    final phoneKeyParts =
        (await KeychainStore.openSSHPublicKey(keyId)).split(' ');
    final phoneKey = phoneKeyParts.take(2).join(' ');
    final deviceName = _deviceLabel();

    final failures = <String>[];
    for (final address in code.addresses) {
      var hostKeyMismatch = false;
      SSHClient? client;
      try {
        final socket = await SSHSocket.connect(
          address,
          code.port,
          timeout: const Duration(seconds: 6),
        );
        client = SSHClient(
          socket,
          username: code.user,
          identities: throwawayIds,
          onVerifyHostKey: (type, fingerprint) {
            final ok = OpenSSHKeyCodec.verifyHostKey(
              pinnedOpenSSHLine: code.hostKey,
              serverType: type,
              serverFingerprint: fingerprint,
            );
            if (!ok) hostKeyMismatch = true;
            return ok;
          },
        );
        await client.authenticated.timeout(const Duration(seconds: 8));
      } catch (e) {
        client?.close();
        if (hostKeyMismatch) {
          // Never fall through to another address after a host-key mismatch.
          throw PairingException(PairingErrorKind.wrongHostKey, address);
        }
        failures.add('$address: $e');
        continue;
      }

      try {
        // The throwaway key's forced command reads SSH_ORIGINAL_COMMAND.
        final request = 'pair $phoneKey $deviceName';
        final session = await client.execute(request);
        final stdoutBytes = await _collectBytes(session.stdout);
        final stderrBytes = await _collectBytes(session.stderr);
        await session.done;

        final stdoutStr = utf8.decode(stdoutBytes, allowMalformed: true);
        final stderrStr = utf8
            .decode(stderrBytes, allowMalformed: true)
            .trim()
            .replaceAll('pulsar: ', '');

        if (!stdoutStr.contains('"paired":true')) {
          throw PairingException(
            PairingErrorKind.refused,
            stderrStr.isNotEmpty
                ? stderrStr
                : "The machine didn't confirm the pairing.",
          );
        }

        return HostConfig(
          id: '${code.machine}-${DateTime.now().millisecondsSinceEpoch}',
          label: code.machine,
          hostname: address,
          port: code.port,
          username: code.user,
          keyId: keyId,
          hostKey: code.hostKey,
          otherAddresses:
              code.addresses.where((a) => a != address).toList(),
        );
      } finally {
        client.close();
      }
    }

    throw PairingException(PairingErrorKind.unreachable, failures.join('; '));
  }

  static String _deviceLabel() {
    if (Platform.isIOS) return 'iPhone';
    if (Platform.isAndroid) return 'Android';
    return Platform.localHostname.isNotEmpty ? Platform.localHostname : 'Mobile';
  }

  static Future<Uint8List> _collectBytes(Stream<Uint8List> stream) async {
    final builder = BytesBuilder(copy: false);
    await for (final chunk in stream) {
      builder.add(chunk);
    }
    return builder.toBytes();
  }
}
