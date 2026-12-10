import 'dart:convert';
import 'dart:typed_data';
import 'package:crypto/crypto.dart';
import 'package:cryptography/cryptography.dart';
import 'package:dartssh2/dartssh2.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pulsar_agents/models/pulsar_models.dart';
import 'package:pulsar_agents/ssh/openssh_key.dart';
import 'package:pulsar_agents/ssh/phone_pairing.dart';
import 'package:pulsar_agents/theme/session_glyph.dart';

void main() {
  group('OpenSSHKeyCodec', () {
    test('encodes Ed25519 private key PEM parseable by dartssh2', () async {
      final ed = Ed25519();
      final kp = await ed.newKeyPairFromSeed(List<int>.generate(32, (i) => i + 1));
      final seed = Uint8List.fromList(await kp.extractPrivateKeyBytes());
      final pub = Uint8List.fromList((await kp.extractPublicKey()).bytes);

      final pem = OpenSSHKeyCodec.encodePrivateKeyPem(
        seed32: seed,
        publicKey32: pub,
        comment: 'test-key',
      );
      expect(pem, startsWith('-----BEGIN OPENSSH PRIVATE KEY-----'));
      expect(pem.trim(), endsWith('-----END OPENSSH PRIVATE KEY-----'));

      final parsed = SSHKeyPair.fromPem(pem);
      expect(parsed, hasLength(1));
    });

    test('verifies pinned host key against SHA-256 and MD5 fingerprints', () {
      final pub = Uint8List.fromList(List<int>.generate(32, (i) => i * 3 & 0xFF));
      final line = OpenSSHKeyCodec.formatAuthorizedKey(pub, comment: 'host');
      final blob = OpenSSHKeyCodec.encodePublicKeyBlob(pub);

      final sha = Uint8List.fromList(sha256.convert(blob).bytes);
      final md5Bytes = Uint8List.fromList(md5.convert(blob).bytes);

      expect(
        OpenSSHKeyCodec.verifyHostKey(
          pinnedOpenSSHLine: line,
          serverType: 'ssh-ed25519',
          serverFingerprint: sha,
        ),
        isTrue,
      );
      expect(
        OpenSSHKeyCodec.verifyHostKey(
          pinnedOpenSSHLine: line,
          serverType: 'ssh-ed25519',
          serverFingerprint: md5Bytes,
        ),
        isTrue,
      );
      expect(
        OpenSSHKeyCodec.verifyHostKey(
          pinnedOpenSSHLine: line,
          serverType: 'ssh-rsa',
          serverFingerprint: sha,
        ),
        isFalse,
      );
      final tampered = Uint8List.fromList(sha)..[0] ^= 0xFF;
      expect(
        OpenSSHKeyCodec.verifyHostKey(
          pinnedOpenSSHLine: line,
          serverType: 'ssh-ed25519',
          serverFingerprint: tampered,
        ),
        isFalse,
      );
    });
  });

  group('PairingCode', () {
    test('parses valid pulsar-pair://v1 payload', () {
      final seed = Uint8List.fromList(List<int>.generate(32, (i) => i));
      final pubBlob = OpenSSHKeyCodec.encodePublicKeyBlob(
        Uint8List.fromList(List<int>.generate(32, (i) => 255 - i)),
      );
      final k = base64Url.encode(pubBlob).replaceAll('=', '');
      final s = base64Url.encode(seed).replaceAll('=', '');
      final uri =
          'pulsar-pair://v1?i=abc123&u=proto&p=2222&h=100.64.0.2,desk.local&n=cherenkov&k=$k&s=$s';

      final code = PairingCode.parse(uri);
      expect(code.id, 'abc123');
      expect(code.user, 'proto');
      expect(code.port, 2222);
      expect(code.addresses, ['100.64.0.2', 'desk.local']);
      expect(code.machine, 'cherenkov');
      expect(code.seed.length, 32);
      expect(code.hostKeyFingerprint, startsWith('SHA256:'));
    });

    test('rejects invalid URI', () {
      expect(
        () => PairingCode.parse('https://example.com'),
        throwsA(isA<PairingException>()),
      );
    });
  });

  group('UnifiedDiffParser', () {
    test('parses multi-file diff with accurate line numbers', () {
      const sample = '''
diff --git a/README.md b/README.md
--- a/README.md
+++ b/README.md
@@ -1,2 +1,3 @@
 line 1
-old
+new
+added
''';
      final files = UnifiedDiffParser.parse(sample);
      expect(files, hasLength(1));
      expect(files.first.fileName, 'README.md');
      expect(files.first.directoryPath, '');
      expect(files.first.additions, 2);
      expect(files.first.deletions, 1);
      expect(files.first.hunks.first.lines[2].newLine, 2);
    });
  });

  group('SessionGlyphSpec', () {
    test('produces 22 curated pairs and deterministic specs', () {
      expect(SessionGlyphSpec.pairs.length, 22);
      final a = SessionGlyphSpec.fromSeed('rpi-port');
      final b = SessionGlyphSpec.fromSeed('rpi-port');
      expect(a.outline, b.outline);
      expect(a.inside, b.inside);
      expect(a.turn, b.turn);
      expect(a.hue, b.hue);
    });
  });
}
