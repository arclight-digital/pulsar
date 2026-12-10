import Citadel
import CryptoKit
import Foundation
import NIO
import NIOSSH

// MARK: - Live PTY Handle

final class TerminalStreamHandle: @unchecked Sendable {
    private let sendHandler: @Sendable (Data) async throws -> Void
    private let resizeHandler: @Sendable (Int, Int) async throws -> Void
    private let closeHandler: @Sendable () async -> Void

    init(
        send: @escaping @Sendable (Data) async throws -> Void,
        resize: @escaping @Sendable (Int, Int) async throws -> Void,
        close: @escaping @Sendable () async -> Void
    ) {
        self.sendHandler = send
        self.resizeHandler = resize
        self.closeHandler = close
    }

    func send(_ data: Data) {
        Task { try? await sendHandler(data) }
    }

    func resize(cols: Int, rows: Int) {
        Task { try? await resizeHandler(cols, rows) }
    }

    func close() {
        Task { await closeHandler() }
    }
}

// MARK: - Transport Protocol

protocol PulsarTransport: Sendable {
    func listSessions() async throws -> [PulsarSession]
    func fetchDiff(session: String, lastTurnOnly: Bool) async throws -> String
    func listInbox() async throws -> [PulsarMessage]
    func sendMessage(to session: String, from sender: String, text: String, replyTo: String?) async throws
    func startSession(agent: String, name: String, directory: String, worktree: Bool, sandbox: Bool) async throws
    func stopSession(name: String) async throws
    func attachTerminal(
        session: String,
        cols: Int,
        rows: Int,
        onOutput: @escaping @Sendable (Data) -> Void,
        onClose: @escaping @Sendable () -> Void
    ) async throws -> TerminalStreamHandle
}

// MARK: - Real SSH Client (Citadel)

actor SSHPulsarClient: PulsarTransport {
    private let host: HostConfig
    private var client: SSHClient?

    init(host: HostConfig) {
        self.host = host
    }

    private func ensureConnected() async throws -> SSHClient {
        if let client, client.isConnected {
            return client
        }
        let key = try KeychainStore.loadOrCreateEd25519(id: host.keyID)
        let username = host.username
        // A paired machine's host key is pinned. One added by hand isn't
        // checked yet: TODO trust it on first use and pin it then.
        let validator: SSHHostKeyValidator
        if let line = host.hostKey, let pinned = try? NIOSSHPublicKey(openSSHPublicKey: line) {
            validator = .trustedKeys([pinned])
        } else {
            validator = .acceptAnything()
        }
        let addresses = [host.hostname] + (host.otherAddresses ?? [])
        var lastError: Error?
        for address in addresses {
            var settings = SSHClientSettings(
                host: address,
                port: host.port,
                authenticationMethod: { .ed25519(username: username, privateKey: key) },
                hostKeyValidator: validator
            )
            settings.connectTimeout = .seconds(addresses.count > 1 ? 6 : 30)
            do {
                let connected = try await SSHClient.connect(to: settings)
                self.client = connected
                return connected
            } catch is InvalidHostKey {
                throw PairingError.wrongHostKey(address)
            } catch {
                lastError = error
            }
        }
        throw lastError ?? PairingError.unreachable(host.hostname)
    }

    private func exec(_ command: String) async throws -> String {
        let ssh = try await ensureConnected()
        let buffer = try await ssh.executeCommand(command)
        return String(buffer: buffer)
    }

    nonisolated func listSessions() async throws -> [PulsarSession] {
        let out = try await exec("/usr/bin/pulsar agent sessions --json")
        guard let data = out.data(using: .utf8), !data.isEmpty else { return [] }
        return try JSONDecoder().decode([PulsarSession].self, from: data)
    }

    nonisolated func fetchDiff(session: String, lastTurnOnly: Bool) async throws -> String {
        let flag = lastTurnOnly ? " --last-turn" : ""
        return try await exec("/usr/bin/pulsar agent diff \(shellQuote(session))\(flag)")
    }

    nonisolated func listInbox() async throws -> [PulsarMessage] {
        let out = try await exec("/usr/bin/pulsar agent inbox --everyone --json")
        guard let data = out.data(using: .utf8), !data.isEmpty else { return [] }
        return try JSONDecoder().decode([PulsarMessage].self, from: data)
    }

    nonisolated func sendMessage(to session: String, from sender: String, text: String, replyTo: String?) async throws {
        var cmd = "/usr/bin/pulsar agent send \(shellQuote(session)) --from \(shellQuote(sender))"
        if let replyTo, !replyTo.isEmpty {
            cmd += " --reply-to \(shellQuote(replyTo))"
        }
        cmd += " \(shellQuote(text))"
        _ = try await exec(cmd)
    }

    nonisolated func startSession(agent: String, name: String, directory: String, worktree: Bool, sandbox: Bool) async throws {
        // Without a terminal, `run --tmux` starts the session detached and exits.
        var cmd = "/usr/bin/pulsar agent run \(shellQuote(agent)) --tmux \(shellQuote(name)) --dir \(shellPath(directory))"
        if worktree { cmd += " --worktree" }
        if sandbox { cmd += " --sandbox" }
        _ = try await exec(cmd)
    }

    nonisolated func stopSession(name: String) async throws {
        _ = try await exec("/usr/bin/pulsar agent sessions --kill \(shellQuote(name))")
    }

    nonisolated func attachTerminal(
        session: String,
        cols: Int,
        rows: Int,
        onOutput: @escaping @Sendable (Data) -> Void,
        onClose: @escaping @Sendable () -> Void
    ) async throws -> TerminalStreamHandle {
        let ssh = try await ensureConnected()
        let pty = SSHChannelRequestEvent.PseudoTerminalRequest(
            wantReply: true,
            term: "xterm-256color",
            terminalCharacterWidth: cols,
            terminalRowHeight: rows,
            terminalPixelWidth: 0,
            terminalPixelHeight: 0,
            terminalModes: .init([:])
        )

        let writerRef = WriterBox()
        let streamTask = Task {
            do {
                try await ssh.withPTY(pty) { inbound, outbound in
                    writerRef.set(outbound)
                    // Attach to the Pulsar tmux session immediately.
                    let attachCmd = "exec /usr/bin/pulsar agent attach \(shellQuote(session))\n"
                    try await outbound.write(ByteBuffer(string: attachCmd))
                    for try await chunk in inbound {
                        switch chunk {
                        case .stdout(let buf), .stderr(let buf):
                            let bytes = Data(buf.readableBytesView)
                            onOutput(bytes)
                        }
                    }
                }
            } catch {
                let msg = "\r\n[disconnected: \(error.localizedDescription)]\r\n"
                onOutput(Data(msg.utf8))
            }
            onClose()
        }

        return TerminalStreamHandle(
            send: { data in
                guard let writer = writerRef.get() else { return }
                try await writer.write(ByteBuffer(bytes: data))
            },
            resize: { newCols, newRows in
                guard let writer = writerRef.get() else { return }
                try await writer.changeSize(cols: newCols, rows: newRows, pixelWidth: 0, pixelHeight: 0)
            },
            close: {
                streamTask.cancel()
            }
        )
    }
}

/// Holds the PTY's stdin writer once the session opens. The stream task sets it
/// and the send/resize closures read it from other tasks, so access is locked.
private final class WriterBox: @unchecked Sendable {
    private let lock = NSLock()
    private var writer: TTYStdinWriter?

    func set(_ writer: TTYStdinWriter) {
        lock.lock(); defer { lock.unlock() }
        self.writer = writer
    }

    func get() -> TTYStdinWriter? {
        lock.lock(); defer { lock.unlock() }
        return writer
    }
}

private func shellQuote(_ s: String) -> String {
    "'" + s.replacingOccurrences(of: "'", with: "'\\''") + "'"
}

/// A path for the remote shell: quoted, except that a leading ~ still means $HOME.
private func shellPath(_ path: String) -> String {
    if path == "~" { return "\"$HOME\"" }
    if path.hasPrefix("~/") { return "\"$HOME\"/" + shellQuote(String(path.dropFirst(2))) }
    return shellQuote(path)
}

// MARK: - Demo Client (for Simulator & App Review)

actor DemoPulsarClient: PulsarTransport {
    private var sessions: [PulsarSession] = [
        PulsarSession(
            name: "rpi-port",
            agent: "claude",
            state: .waiting,
            waitingFor: "turn",
            started: Int(Date().timeIntervalSince1970) - 2400,
            dir: "/var/home/proto/projects/arclight/pulsar",
            worktreeOf: nil,
            conversation: "demo-1",
            snapshots: 4,
            archived: nil,
            title: "Raspberry Pi 4 aarch64 variant",
            lastActive: Int(Date().timeIntervalSince1970) - 45,
            project: "/var/home/proto/projects/arclight/pulsar",
            exited: nil,
            sandbox: "off",
            icon: nil,
            account: nil,
            staged: 1
        ),
        PulsarSession(
            name: "theme-contrast",
            agent: "agy",
            state: .running,
            waitingFor: nil,
            started: Int(Date().timeIntervalSince1970) - 900,
            dir: "/var/home/proto/projects/arclight/pulsar",
            worktreeOf: "/var/home/proto/projects/arclight/pulsar",
            conversation: "demo-2",
            snapshots: 2,
            archived: nil,
            title: "WCAG contrast audit",
            lastActive: Int(Date().timeIntervalSince1970) - 5,
            project: "/var/home/proto/projects/arclight/pulsar",
            exited: nil,
            sandbox: "on",
            icon: nil,
            account: nil,
            staged: 0
        ),
    ]

    private var messages: [PulsarMessage] = [
        PulsarMessage(
            id: "m1733690000-a1b2",
            at: Int(Date().timeIntervalSince1970) - 180,
            from: "theme-contrast",
            to: "rpi-port",
            text: "Heads up: glass defaults are verified off on rpi in theme.rs.",
            re: nil,
            job: nil,
            auto: false,
            announce: false,
            read: false,
            deleted: nil
        )
    ]

    nonisolated func listSessions() async throws -> [PulsarSession] {
        await sessions
    }

    nonisolated func fetchDiff(session: String, lastTurnOnly: Bool) async throws -> String {
        """
        diff --git a/system_files.rpi/usr/share/glib-2.0/schemas/zz1-pulsar-theme.gschema.override b/system_files.rpi/usr/share/glib-2.0/schemas/zz1-pulsar-theme.gschema.override
        --- a/system_files.rpi/usr/share/glib-2.0/schemas/zz1-pulsar-theme.gschema.override
        +++ b/system_files.rpi/usr/share/glib-2.0/schemas/zz1-pulsar-theme.gschema.override
        @@ -1,6 +1,11 @@
         [org.gnome.shell]
        -enabled-extensions=['gamescale@arclight.digital', 'pulsar-theme@arclight.digital']
        +enabled-extensions=['pulsar-theme@arclight.digital']
        +
        +[org.gnome.shell.extensions.pulsar-theme]
        +glass=false
        +window-glass=false
        +lighting=false
        """
    }

    nonisolated func listInbox() async throws -> [PulsarMessage] {
        await messages
    }

    nonisolated func sendMessage(to session: String, from sender: String, text: String, replyTo: String?) async throws {
        await appendMessage(PulsarMessage(
            id: "m\(Int(Date().timeIntervalSince1970))-demo",
            at: Int(Date().timeIntervalSince1970),
            from: sender,
            to: session,
            text: text,
            re: replyTo,
            job: nil,
            auto: false,
            announce: false,
            read: false,
            deleted: nil
        ))
    }

    private func appendMessage(_ msg: PulsarMessage) {
        messages.append(msg)
    }

    nonisolated func startSession(agent: String, name: String, directory: String, worktree: Bool, sandbox: Bool) async throws {
        await appendSession(PulsarSession(
            name: name,
            agent: agent,
            state: .running,
            waitingFor: nil,
            started: Int(Date().timeIntervalSince1970),
            dir: directory,
            worktreeOf: worktree ? directory : nil,
            conversation: nil,
            snapshots: 0,
            archived: nil,
            title: nil,
            lastActive: Int(Date().timeIntervalSince1970),
            project: directory,
            exited: nil,
            sandbox: sandbox ? "on" : "off",
            icon: nil,
            account: nil,
            staged: 0
        ))
    }

    private func appendSession(_ s: PulsarSession) {
        sessions.insert(s, at: 0)
    }

    nonisolated func stopSession(name: String) async throws {
        await markEnded(name)
    }

    private func markEnded(_ name: String) {
        sessions = sessions.map { s in
            guard s.name == name else { return s }
            return PulsarSession(
                name: s.name, agent: s.agent, state: .ended, waitingFor: nil,
                started: s.started, dir: s.dir, worktreeOf: s.worktreeOf,
                conversation: s.conversation, snapshots: s.snapshots,
                archived: s.archived, title: s.title, lastActive: s.lastActive,
                project: s.project, exited: 0, sandbox: s.sandbox,
                icon: s.icon, account: s.account, staged: s.staged
            )
        }
    }

    nonisolated func attachTerminal(
        session: String,
        cols: Int,
        rows: Int,
        onOutput: @escaping @Sendable (Data) -> Void,
        onClose: @escaping @Sendable () -> Void
    ) async throws -> TerminalStreamHandle {
        let banner = "\u{1B}[1;36m● Pulsar Demo Terminal\u{1B}[0m — attached to \u{1B}[1m\(session)\u{1B}[0m (\(cols)x\(rows))\r\n"
            + "\u{1B}[90mType below to test input; switch to a real SSH host in the sidebar.\u{1B}[0m\r\n\r\n> "
        onOutput(Data(banner.utf8))
        return TerminalStreamHandle(
            send: { data in
                if let str = String(data: data, encoding: .utf8), str.contains("\r") {
                    onOutput(Data("\r\n\u{1B}[32m[demo]\u{1B}[0m received input.\r\n> ".utf8))
                } else {
                    onOutput(data)
                }
            },
            resize: { _, _ in },
            close: { onClose() }
        )
    }
}
