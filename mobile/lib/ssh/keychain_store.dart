import 'dart:convert';
import 'dart:typed_data';
import 'package:cryptography/cryptography.dart';
import 'package:dartssh2/dartssh2.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'openssh_key.dart';

/// This device's SSH key is stored but can't be read, as after a restore from
/// another device's backup.
class UnreadableKeyException implements Exception {
  const UnreadableKeyException();

  @override
  String toString() =>
      "This device's SSH key can't be read. Open Edit machine to create a new one.";
}

/// Persists Ed25519 SSH keys in iOS Keychain and Android Keystore via
/// `flutter_secure_storage`. Private key material never leaves the device.
class KeychainStore {
  static const _iosOptions = IOSOptions(
    accessibility: KeychainAccessibility.first_unlock_this_device,
  );
  static const _storage = FlutterSecureStorage(
    aOptions: AndroidOptions(encryptedSharedPreferences: true),
    iOptions: _iosOptions,
  );

  static final _ed25519 = Ed25519();

  static String _storageKey(String id) => 'pulsar.ssh.ed25519.$id';

  /// Loads an existing 32-byte Ed25519 seed or generates and stores a new one.
  static Future<SimpleKeyPair> loadOrCreateKeyPair(String id) async {
    final Uint8List? seed;
    try {
      final stored = await _storage.read(key: _storageKey(id));
      seed = stored == null || stored.isEmpty ? null : base64Decode(stored);
    } catch (_) {
      // Never replaced without asking: machines know the old one.
      throw const UnreadableKeyException();
    }
    if (seed != null && seed.length == 32) {
      return _ed25519.newKeyPairFromSeed(seed);
    }
    return _createKeyPair(id, _storage);
  }

  /// Replaces a key that can't be read. On Android the whole store has to go,
  /// which the plugin does itself with `resetOnError`.
  static Future<void> replaceKeyPair(String id) async {
    await _createKeyPair(
      id,
      const FlutterSecureStorage(
        aOptions: AndroidOptions(
          encryptedSharedPreferences: true,
          resetOnError: true,
        ),
        iOptions: _iosOptions,
      ),
    );
  }

  static Future<SimpleKeyPair> _createKeyPair(
    String id,
    FlutterSecureStorage storage,
  ) async {
    final generated = await _ed25519.newKeyPair();
    final seed = await generated.extractPrivateKeyBytes();
    await storage.write(key: _storageKey(id), value: base64Encode(seed));
    return generated;
  }

  /// Returns `"ssh-ed25519 <base64> <comment>"` for `authorized_keys`.
  static Future<String> openSSHPublicKey(
    String id, {
    String comment = 'pulsar-mobile',
  }) async {
    final pair = await loadOrCreateKeyPair(id);
    final pub = await pair.extractPublicKey();
    return OpenSSHKeyCodec.formatAuthorizedKey(
      Uint8List.fromList(pub.bytes),
      comment: comment,
    );
  }

  /// Returns `dartssh2` `SSHKeyPair` identities for `SSHClient`.
  static Future<List<SSHKeyPair>> sshIdentities(String id) async {
    final pair = await loadOrCreateKeyPair(id);
    final seed = Uint8List.fromList(await pair.extractPrivateKeyBytes());
    final pub = Uint8List.fromList((await pair.extractPublicKey()).bytes);
    final pem = OpenSSHKeyCodec.encodePrivateKeyPem(
      seed32: seed,
      publicKey32: pub,
    );
    return SSHKeyPair.fromPem(pem);
  }

  /// Builds `dartssh2` identities directly from a 32-byte throwaway seed
  /// (used for one-shot `pulsar machine pair` codes).
  static Future<List<SSHKeyPair>> sshIdentitiesFromSeed(Uint8List seed32) async {
    final pair = await _ed25519.newKeyPairFromSeed(seed32);
    final pub = Uint8List.fromList((await pair.extractPublicKey()).bytes);
    final pem = OpenSSHKeyCodec.encodePrivateKeyPem(
      seed32: seed32,
      publicKey32: pub,
      comment: 'pulsar-pair',
    );
    return SSHKeyPair.fromPem(pem);
  }

  static Future<void> delete(String id) => _storage.delete(key: _storageKey(id));
}
