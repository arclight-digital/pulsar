import 'dart:convert';
import 'dart:typed_data';
import 'package:crypto/crypto.dart';

/// Pure-Dart OpenSSH Ed25519 encoding and host-key fingerprint verification.
///
/// Produces standard `openssh-key-v1` PEM blocks consumable by `SSHKeyPair.fromPem`
/// in `dartssh2` as well as OpenSSH `ssh-keygen`, plus exact SHA-256 / MD5 host
/// key verification against `pulsar machine pair` codes.
abstract final class OpenSSHKeyCodec {
  static const _ed25519Type = 'ssh-ed25519';

  /// Encodes a 32-byte Ed25519 public key into the OpenSSH wire blob:
  /// `string("ssh-ed25519") || string(publicKey32)`.
  static Uint8List encodePublicKeyBlob(Uint8List publicKey32) {
    if (publicKey32.length != 32) {
      throw ArgumentError('Ed25519 public key must be 32 bytes');
    }
    final out = BytesBuilder(copy: false);
    _writeString(out, utf8.encode(_ed25519Type));
    _writeString(out, publicKey32);
    return out.toBytes();
  }

  /// Formats `"ssh-ed25519 <base64> <comment>"` for `~/.ssh/authorized_keys`.
  static String formatAuthorizedKey(
    Uint8List publicKey32, {
    String comment = 'pulsar-mobile',
  }) {
    final blob = encodePublicKeyBlob(publicKey32);
    final b64 = base64Encode(blob);
    return comment.isEmpty ? '$_ed25519Type $b64' : '$_ed25519Type $b64 $comment';
  }

  /// Encodes a 32-byte Ed25519 seed and 32-byte public key as an unencrypted
  /// OpenSSH private key PEM (`-----BEGIN OPENSSH PRIVATE KEY-----`).
  static String encodePrivateKeyPem({
    required Uint8List seed32,
    required Uint8List publicKey32,
    String comment = 'pulsar-mobile',
    int checkInt = 0x50554C53, // "PULS"
  }) {
    if (seed32.length != 32 || publicKey32.length != 32) {
      throw ArgumentError('Ed25519 seed and public key must each be 32 bytes');
    }
    final pubBlob = encodePublicKeyBlob(publicKey32);

    // Private section: checkint, checkint, keytype, pub32, (seed32||pub32), comment, pad 1..N
    final priv = BytesBuilder(copy: false);
    _writeUint32(priv, checkInt);
    _writeUint32(priv, checkInt);
    _writeString(priv, utf8.encode(_ed25519Type));
    _writeString(priv, publicKey32);
    final priv64 = Uint8List(64)
      ..setRange(0, 32, seed32)
      ..setRange(32, 64, publicKey32);
    _writeString(priv, priv64);
    _writeString(priv, utf8.encode(comment));

    // Pad to 8-byte cipher block boundary (cipher = "none") with 1, 2, 3, ...
    var pad = 1;
    while (priv.length % 8 != 0) {
      priv.addByte(pad++);
    }
    final privBytes = priv.toBytes();

    // Outer openssh-key-v1 envelope
    final outer = BytesBuilder(copy: false);
    outer.add(utf8.encode('openssh-key-v1'));
    outer.addByte(0); // NUL terminator
    _writeString(outer, utf8.encode('none')); // ciphername
    _writeString(outer, utf8.encode('none')); // kdfname
    _writeString(outer, const <int>[]); // kdfoptions
    _writeUint32(outer, 1); // number of keys
    _writeString(outer, pubBlob);
    _writeString(outer, privBytes);

    final b64 = base64Encode(outer.toBytes());
    final lines = <String>['-----BEGIN OPENSSH PRIVATE KEY-----'];
    for (var i = 0; i < b64.length; i += 70) {
      final end = (i + 70 < b64.length) ? i + 70 : b64.length;
      lines.add(b64.substring(i, end));
    }
    lines.add('-----END OPENSSH PRIVATE KEY-----');
    return '${lines.join('\n')}\n';
  }

  /// Extracts `(keyType, wireBlob)` from `"ssh-ed25519 AAAA..."`.
  static (String, Uint8List)? parseAuthorizedKey(String openSSHLine) {
    final parts = openSSHLine.trim().split(RegExp(r'\s+'));
    if (parts.length < 2) return null;
    try {
      return (parts[0], Uint8List.fromList(base64Decode(parts[1])));
    } catch (_) {
      return null;
    }
  }

  /// Returns `"SHA256:<unpadded-base64>"` as `ssh-keygen -lf` displays it.
  static String sha256Fingerprint(String openSSHLine) {
    final parsed = parseAuthorizedKey(openSSHLine);
    if (parsed == null) return 'SHA256:invalid';
    final digest = sha256.convert(parsed.$2).bytes;
    final b64 = base64Encode(digest).replaceAll('=', '');
    return 'SHA256:$b64';
  }

  /// Verifies a server host key callback from `dartssh2` (`type`, `fingerprint`)
  /// against a pinned OpenSSH public key line (`"ssh-ed25519 AAAA..."`).
  ///
  /// Handles `dartssh2` passing 32-byte raw SHA-256 (v2.17+), 16-byte raw MD5
  /// (older v2.x), or UTF-8 `"SHA256:..."` fingerprint bytes.
  static bool verifyHostKey({
    required String pinnedOpenSSHLine,
    required String serverType,
    required Uint8List serverFingerprint,
  }) {
    final parsed = parseAuthorizedKey(pinnedOpenSSHLine);
    if (parsed == null) return false;
    final (pinnedType, blob) = parsed;
    if (serverType != pinnedType) return false;

    if (serverFingerprint.length == 32) {
      final expectedSha = sha256.convert(blob).bytes;
      return _constantTimeEquals(serverFingerprint, expectedSha);
    }
    if (serverFingerprint.length == 16) {
      final expectedMd5 = md5.convert(blob).bytes;
      return _constantTimeEquals(serverFingerprint, expectedMd5);
    }
    // Fallback if a dartssh2 version passes UTF-8 "SHA256:..." bytes
    try {
      final text = utf8.decode(serverFingerprint).trim();
      final expected = sha256Fingerprint(pinnedOpenSSHLine);
      return text == expected || text == expected.replaceFirst('SHA256:', '');
    } catch (_) {
      return false;
    }
  }

  /// `"ssh-ed25519 SHA256:..."` for a key a server presented, from what
  /// `dartssh2` hands its host key callback: that text as UTF-8 bytes, or the
  /// raw hash in some versions.
  static String fingerprintLine(String type, Uint8List fingerprint) {
    if (fingerprint.length > 32) {
      final text = utf8.decode(fingerprint).trim().replaceAll('=', '');
      return '$type ${text.startsWith('SHA256:') ? text : 'SHA256:$text'}';
    }
    final hash = fingerprint.length == 16 ? 'MD5' : 'SHA256';
    return '$type $hash:${base64Encode(fingerprint).replaceAll('=', '')}';
  }

  /// Decodes base64url with or without trailing `=` padding.
  static Uint8List? decodeBase64Url(String input) {
    var normalized = input.replaceAll('-', '+').replaceAll('_', '/');
    final rem = normalized.length % 4;
    if (rem != 0) {
      normalized += '=' * (4 - rem);
    }
    try {
      return Uint8List.fromList(base64Decode(normalized));
    } catch (_) {
      return null;
    }
  }

  static void _writeUint32(BytesBuilder out, int value) {
    out.addByte((value >> 24) & 0xFF);
    out.addByte((value >> 16) & 0xFF);
    out.addByte((value >> 8) & 0xFF);
    out.addByte(value & 0xFF);
  }

  static void _writeString(BytesBuilder out, List<int> bytes) {
    _writeUint32(out, bytes.length);
    out.add(bytes);
  }

  static bool _constantTimeEquals(List<int> a, List<int> b) {
    if (a.length != b.length) return false;
    var diff = 0;
    for (var i = 0; i < a.length; i++) {
      diff |= a[i] ^ b[i];
    }
    return diff == 0;
  }
}
