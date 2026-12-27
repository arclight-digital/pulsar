import 'dart:convert';
import 'dart:io';
import 'dart:math' as math;
import 'dart:typed_data';
import 'package:crypto/crypto.dart';
import 'package:cryptography/cryptography.dart';
import 'package:dartssh2/dartssh2.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:pulsar_agents/models/pulsar_models.dart';
import 'package:pulsar_agents/ssh/openssh_key.dart';
import 'package:pulsar_agents/ssh/phone_pairing.dart';
import 'package:pulsar_agents/theme/pulsar_theme.dart';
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

  group('SessionUsage formatting', () {
    test('formats Claude model IDs and permission modes like desktop Agents', () {
      expect(
        const SessionUsage(model: 'claude-opus-4-6').shortModelName,
        'Opus 4.6',
      );
      expect(
        const SessionUsage(model: 'claude-opus-4').shortModelName,
        'Opus 4',
      );
      expect(
        const SessionUsage(model: 'gpt-5-codex').shortModelName,
        'gpt-5-codex',
      );

      final edits = const SessionUsage(mode: 'acceptEdits').modeInfo;
      expect(edits?.label, 'Edits without asking');
      expect(edits?.warn, isFalse);

      final bypass = const SessionUsage(mode: 'bypassPermissions').modeInfo;
      expect(bypass?.label, 'Never asks');
      expect(bypass?.warn, isTrue);

      final codex = SessionUsage.fromJson({
        'model': 'gpt-5-codex',
        'context': 12000,
        'mode': {'approval': 'never', 'sandbox': 'danger-full-access'},
      });
      expect(codex.mode, 'never · danger-full-access');
      expect(codex.modeInfo?.warn, isTrue);
    });
  });

  group('PulsarFonts', () {
    test('uses Isophase Sans and Isophase Mono with all static faces and OFL licenses bundled', () {
      expect(PulsarFonts.display, 'Isophase Sans');
      expect(PulsarFonts.mono, 'Isophase Mono');

      final pubspec = File('pubspec.yaml').readAsStringSync();
      final assetMatches = RegExp(r'asset:\s*(assets/fonts/[^\s]+)')
          .allMatches(pubspec)
          .map((m) => m.group(1)!)
          .toList();

      final sansAssets =
          assetMatches.where((p) => p.startsWith('assets/fonts/isophase-sans/')).toList();
      final monoAssets =
          assetMatches.where((p) => p.startsWith('assets/fonts/isophase-mono/')).toList();
      expect(sansAssets, hasLength(16));
      expect(monoAssets, hasLength(10));

      for (final rel in [
        ...assetMatches,
        'assets/fonts/isophase-sans/OFL.txt',
        'assets/fonts/isophase-mono/OFL.txt',
      ]) {
        final f = File(rel);
        expect(f.existsSync(), isTrue, reason: 'missing bundled font file: $rel');
        expect(f.lengthSync(), greaterThan(0), reason: 'empty font file: $rel');
      }
    });
  });

  group('PulsarThemeCatalog', () {
    test('ships all 24 Pulsar desktop themes (40 palettes) in canonical order', () {
      expect(PulsarThemeCatalog.all, hasLength(24));
      final dual = PulsarThemeCatalog.all.where((t) => t.supportsBoth).toList();
      final darkOnly = PulsarThemeCatalog.all
          .where((t) => t.supportsDark && !t.supportsLight)
          .toList();
      final lightOnly = PulsarThemeCatalog.all
          .where((t) => !t.supportsDark && t.supportsLight)
          .toList();
      expect(dual, hasLength(16));
      expect(darkOnly, hasLength(7));
      expect(lightOnly, hasLength(1));
      expect(lightOnly.single.id, 'alucard');

      expect(
        PulsarThemeCatalog.all.map((t) => t.id).toList(),
        [
          'pulsar',
          'pulsar-holo',
          'ayu',
          'catppuccin',
          'everforest',
          'flexoki',
          'gruvbox',
          'kanagawa',
          'nord',
          'one',
          'oxocarbon',
          'redshift',
          'regolith',
          'rose-pine',
          'solarized',
          'tokyo-night',
          'amber',
          'dracula',
          'eclipse',
          'magnetosphere',
          'phosphor',
          'poimandres',
          'synthwave-84',
          'alucard',
        ],
      );

      // Single-mode themes pin effective ThemeMode and resolve to their sole variant.
      final dracula = PulsarThemeCatalog.byId('dracula');
      expect(dracula.effectiveThemeMode(ThemeMode.light), ThemeMode.dark);
      expect(dracula.resolve(Brightness.light).brightness, Brightness.dark);
      expect(
        PulsarTheme.build(Brightness.light, themeId: 'dracula').brightness,
        Brightness.dark,
      );

      final alucard = PulsarThemeCatalog.byId('alucard');
      expect(alucard.effectiveThemeMode(ThemeMode.dark), ThemeMode.light);
      expect(alucard.resolve(Brightness.dark).brightness, Brightness.light);
      expect(
        PulsarTheme.build(Brightness.dark, themeId: 'alucard').brightness,
        Brightness.light,
      );

      // Unknown theme IDs fall back cleanly to Pulsar.
      expect(PulsarThemeCatalog.byId('unknown-theme').id, 'pulsar');
    });
  });

  group('PulsarColors WCAG AA contrast', () {
    double luminance(Color c) {
      double ch(double v) =>
          v <= 0.03928 ? v / 12.92 : math.pow((v + 0.055) / 1.055, 2.4).toDouble();
      return 0.2126 * ch(c.r) + 0.7152 * ch(c.g) + 0.0722 * ch(c.b);
    }

    double contrast(Color a, Color b) {
      final la = luminance(a);
      final lb = luminance(b);
      final hi = math.max(la, lb);
      final lo = math.min(la, lb);
      return (hi + 0.05) / (lo + 0.05);
    }

    test('all 24 themes (40 palettes) meet WCAG AA (>= 4.5:1) on all UI text pairs', () {
      var checkedVariants = 0;
      for (final theme in PulsarThemeCatalog.all) {
        final variants = <(String, PulsarColors)>[
          if (theme.dark != null) ('${theme.id} dark', theme.dark!),
          if (theme.light != null) ('${theme.id} light', theme.light!),
        ];
        for (final (name, p) in variants) {
          checkedVariants++;
          expect(p.swatchDots, hasLength(8), reason: '$name swatchDots length');
          final pairs = <(String, Color, Color)>[
            ('star on ink', p.star, p.ink),
            ('star on surface', p.star, p.surface),
            ('star on card', p.star, p.card),
            ('star on elevated', p.star, p.elevated),
            ('dim on ink', p.dim, p.ink),
            ('dim on surface', p.dim, p.surface),
            ('dim on card', p.dim, p.card),
            ('muted on ink', p.muted, p.ink),
            ('muted on card', p.muted, p.card),
            ('accent on card', p.accent, p.card),
            ('accent on accentSoft', p.accent, p.accentSoft),
            ('star on accentSoft', p.star, p.accentSoft),
            ('onAccent on accent', p.onAccent, p.accent),
            ('peri on card', p.peri, p.card),
            ('peri on surface', p.peri, p.surface),
            ('peri on elevated', p.peri, p.elevated),
            ('violet on card', p.violet, p.card),
            ('green on card', p.green, p.card),
            ('green on greenSoft', p.green, p.greenSoft),
            ('red on card', p.red, p.card),
            ('red on redSoft', p.red, p.redSoft),
            ('orange on orangeSoft', p.orange, p.orangeSoft),
            ('star on terminalStatusBar', p.star, p.terminalStatusBar),
            ('dim on terminalStatusBar', p.dim, p.terminalStatusBar),
            ('accent on terminalStatusBar', p.accent, p.terminalStatusBar),
            ('orange on terminalStatusBar', p.orange, p.terminalStatusBar),
            ('red on terminalStatusBar', p.red, p.terminalStatusBar),
            (
              'terminal foreground on background',
              p.terminalTheme.foreground,
              p.terminalTheme.background,
            ),
          ];
          for (final (label, fg, bg) in pairs) {
            final ratio = contrast(fg, bg);
            expect(
              ratio,
              greaterThanOrEqualTo(4.5),
              reason: '$name $label contrast ${ratio.toStringAsFixed(2)}:1 < 4.5:1',
            );
          }
        }
      }
      expect(checkedVariants, 40);
    });
  });
}
