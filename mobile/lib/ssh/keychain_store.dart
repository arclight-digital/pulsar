import 'dart:convert';
import 'dart:typed_data';
import 'package:cryptography/cryptography.dart';
import 'package:dartssh2/dartssh2.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'openssh_key.dart';

/// Persists Ed25519 SSH keys in iOS Keychain and Android Keystore via
/// `flutter_secure_storage`. Private key material never leaves the device.
class KeychainStore {
  static const _storage = FlutterSecureStorage(
    aOptions: AndroidOptions(encryptedSharedPreferences: true),
    iOptions: IOSOptions(accessibility: KeychainAccessibility.first_unlock_this_device),
  );

  static final _ed25519 = Ed25519();

  static String _storageKey(String id) => 'pulsar.ssh.ed25519.$id';

  /// Loads an existing 32-byte Ed25519 seed or generates and stores a new one.
  static Future<SimpleKeyPair> loadOrCreateKeyPair(String id) async {
    final stored = await _storage.read(key: _storageKey(id));
    if (stored != null && stored.isNotEmpty) {
      final seed = base64Decode(stored);
      if (seed.length == 32) {
        return _ed25519.newKeyPairFromSeed(seed);
      }
    }
    final generated = await _ed25519.newKeyPair();
    final seed = await generated.extractPrivateKeyBytes();
    await _storage.write(key: _storageKey(id), value: base64Encode(seed));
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
