import Citadel
import CryptoKit
import Foundation
import NIO
import NIOSSH
import UIKit

/// What `pulsar machine pair` puts in its QR code:
/// `pulsar-pair://v1?i=<id>&u=<user>&p=<port>&h=<addr,addr>&n=<machine>&k=<host key>&s=<seed>`.
/// `k` and `s` are base64url; `s` is the seed of a throwaway Ed25519 key that
/// can only run the pairing command on that machine, once, for ten minutes.
struct PairingCode: Equatable {
    let id: String
    let user: String
    let port: Int
    let addresses: [String]
    let machine: String
    /// The machine's host key as an OpenSSH line, "ssh-ed25519 AAAA…".
    let hostKey: String
    let seed: Data

    static let scheme = "pulsar-pair"

    /// The host key's fingerprint as ssh prints it: SHA256, base64, no padding.
    var hostKeyFingerprint: String {
        let blob = hostKey.split(separator: " ").dropFirst().first.flatMap { Data(base64Encoded: String($0)) } ?? Data()
        let digest = Data(SHA256.hash(data: blob)).base64EncodedString()
        return "SHA256:" + digest.replacingOccurrences(of: "=", with: "")
    }

    init(_ text: String) throws {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let url = URLComponents(string: trimmed),
              url.scheme == Self.scheme,
              url.host == "v1",
              let items = url.queryItems
        else { throw PairingError.notACode }
        func value(_ name: String) -> String? {
            items.first { $0.name == name }?.value.flatMap { $0.isEmpty ? nil : $0 }
        }
        guard let id = value("i"), let user = value("u"), let hosts = value("h"),
              let keyB64 = value("k"), let seedB64 = value("s"),
              let keyBlob = Data(base64URL: keyB64), let seed = Data(base64URL: seedB64), seed.count == 32
        else { throw PairingError.notACode }
        self.id = id
        self.user = user
        self.port = value("p").flatMap(Int.init) ?? 22
        self.addresses = hosts.split(separator: ",").map(String.init).filter { !$0.isEmpty }
        self.machine = value("n") ?? addresses.first ?? "Pulsar"
        self.hostKey = "ssh-ed25519 " + keyBlob.base64EncodedString()
        self.seed = seed
        guard !addresses.isEmpty else { throw PairingError.notACode }
    }
}

enum PairingError: LocalizedError {
    case notACode
    case unreachable(String)
    case refused(String)
    case wrongHostKey(String)

    var errorDescription: String? {
        switch self {
        case .notACode:
            return "That isn't a Pulsar pairing code. Show one on the machine with Pair a Phone, or pulsar machine pair."
        case .unreachable(let detail):
            let base = "Couldn't reach the machine at any of its addresses. Check that this device is on the same network or Tailscale."
            let extra = detail.trimmingCharacters(in: .whitespacesAndNewlines)
            return extra.isEmpty ? base : "\(base) (\(extra))"
        case .refused(let message):
            return message
        case .wrongHostKey(let address):
            return "\(address) answered with a different host key than the one in the code, so nothing was sent. Something between this device and the machine may be posing as it. Pair on a network you trust."
        }
    }
}

enum PhonePairing {
    /// Pairs with the machine in `code`, sending the public half of this
    /// phone's Keychain key. Returns the machine as a host to save.
    static func pair(_ code: PairingCode, keyID: String) async throws -> HostConfig {
        let throwaway = try Curve25519.Signing.PrivateKey(rawRepresentation: code.seed)
        let hostKey = try NIOSSHPublicKey(openSSHPublicKey: code.hostKey)
        let phoneKey = try KeychainStore.openSSHPublicKey(id: keyID)
            .split(separator: " ").prefix(2).joined(separator: " ")
        let phoneName = await MainActor.run { UIDevice.current.name }
        let user = code.user

        var failures: [String] = []
        for address in code.addresses {
            var settings = SSHClientSettings(
                host: address,
                port: code.port,
                authenticationMethod: { .ed25519(username: user, privateKey: throwaway) },
                hostKeyValidator: .trustedKeys([hostKey])
            )
            settings.connectTimeout = .seconds(6)
            let client: SSHClient
            do {
                client = try await SSHClient.connect(to: settings)
            } catch is InvalidHostKey {
                // never fall through to another address after this
                throw PairingError.wrongHostKey(address)
            } catch {
                failures.append("\(address): \(error.localizedDescription)")
                continue
            }
            defer { Task { try? await client.close() } }

            // The throwaway key's forced command reads this request from
            // SSH_ORIGINAL_COMMAND; it can't run anything else.
            let request = "pair \(phoneKey) \(phoneName)"
            var stdout = ""
            var stderr = ""
            do {
                let stream = try await client.executeCommandStream(request)
                for try await chunk in stream {
                    switch chunk {
                    case .stdout(let buf): stdout += String(buffer: buf)
                    case .stderr(let buf): stderr += String(buffer: buf)
                    }
                }
            } catch {
                let message = stderr.trimmingCharacters(in: .whitespacesAndNewlines)
                    .replacingOccurrences(of: "pulsar: ", with: "")
                throw PairingError.refused(message.isEmpty ? error.localizedDescription : message)
            }
            guard stdout.contains("\"paired\":true") else {
                throw PairingError.refused("The machine didn't confirm the pairing.")
            }
            return HostConfig(
                label: code.machine,
                hostname: address,
                port: code.port,
                username: code.user,
                keyID: keyID,
                hostKey: code.hostKey,
                otherAddresses: code.addresses.filter { $0 != address }
            )
        }
        throw PairingError.unreachable(failures.joined(separator: "; "))
    }
}

extension Data {
    init?(base64URL: String) {
        var s = base64URL.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        s += String(repeating: "=", count: (4 - s.count % 4) % 4)
        self.init(base64Encoded: s)
    }
}
