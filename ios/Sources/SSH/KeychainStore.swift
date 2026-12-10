import CryptoKit
import Foundation
import Security

/// Manages Ed25519 SSH private keys in the iOS Keychain and formats the
/// matching OpenSSH `authorized_keys` public key string.
enum KeychainStore {
    private static let service = "digital.arclight.PulsarAgents.ssh"

    static func loadOrCreateEd25519(id: String) throws -> Curve25519.Signing.PrivateKey {
        if let raw = loadRaw(id: id) {
            return try Curve25519.Signing.PrivateKey(rawRepresentation: raw)
        }
        let key = Curve25519.Signing.PrivateKey()
        try saveRaw(key.rawRepresentation, id: id)
        return key
    }

    static func openSSHPublicKey(id: String, comment: String = "pulsar-ios") throws -> String {
        let key = try loadOrCreateEd25519(id: id)
        let pubBytes = key.publicKey.rawRepresentation
        // OpenSSH wire format: uint32 len("ssh-ed25519") + "ssh-ed25519" + uint32 len(pub) + pub
        var blob = Data()
        appendSSHString("ssh-ed25519".data(using: .utf8)!, to: &blob)
        appendSSHString(pubBytes, to: &blob)
        return "ssh-ed25519 \(blob.base64EncodedString()) \(comment)"
    }

    static func delete(id: String) {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: id,
        ]
        SecItemDelete(query as CFDictionary)
    }

    // MARK: - Private

    private static func appendSSHString(_ data: Data, to out: inout Data) {
        var len = UInt32(data.count).bigEndian
        out.append(Data(bytes: &len, count: 4))
        out.append(data)
    }

    private static func loadRaw(id: String) -> Data? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: id,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        guard status == errSecSuccess else { return nil }
        return item as? Data
    }

    private static func saveRaw(_ data: Data, id: String) throws {
        delete(id: id)
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: id,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
            kSecValueData as String: data,
        ]
        let status = SecItemAdd(query as CFDictionary, nil)
        guard status == errSecSuccess else {
            throw NSError(domain: NSOSStatusErrorDomain, code: Int(status))
        }
    }
}
