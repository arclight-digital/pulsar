import Foundation

// MARK: - Host Configuration

struct HostConfig: Identifiable, Codable, Hashable {
    var id: UUID = UUID()
    var label: String
    var hostname: String
    var port: Int = 22
    var username: String
    /// Keychain key identifier for the ed25519 private key (defaults to shared app key).
    var keyID: String = "pulsar-default-ed25519"
    var isDemo: Bool = false
    /// The machine's SSH host key ("ssh-ed25519 AAAA…"), from its pairing
    /// code. When set, a connection to anything else is refused.
    var hostKey: String? = nil
    /// The machine's other addresses from its pairing code (LAN, .local,
    /// Tailscale), tried in order when `hostname` doesn't answer.
    var otherAddresses: [String]? = nil

    static let demo = HostConfig(
        id: UUID(uuidString: "00000000-0000-0000-0000-000000000001")!,
        label: "Demo Pulsar Box",
        hostname: "demo.pulsar.local",
        port: 22,
        username: "proto",
        isDemo: true
    )
}

// MARK: - Pulsar Session (`pulsar agent sessions --json`)

struct PulsarSession: Identifiable, Codable, Hashable {
    var id: String { name }

    let name: String
    let agent: String?
    let state: SessionState
    let waitingFor: String?
    let started: Int?
    let dir: String?
    let worktreeOf: String?
    let conversation: String?
    let snapshots: Int
    let archived: Int?
    let title: String?
    let lastActive: Int?
    let project: String?
    let exited: Int?
    let sandbox: String?
    let icon: String?
    let account: String?
    let staged: Int

    enum CodingKeys: String, CodingKey {
        case name, agent, state, started, dir, conversation, snapshots
        case archived, title, project, exited, sandbox, icon, account, staged
        case waitingFor = "waiting_for"
        case worktreeOf = "worktree_of"
        case lastActive = "last_active"
    }

    enum SessionState: String, Codable, Hashable {
        case running
        case waiting
        case ended
    }

    var displayTitle: String {
        if let title, !title.isEmpty { return title }
        return name
    }

    var projectName: String {
        let raw = project ?? dir ?? ""
        if raw.isEmpty { return "Other" }
        return URL(fileURLWithPath: raw).lastPathComponent
    }

    var lastActiveDate: Date? {
        guard let lastActive else { return nil }
        return Date(timeIntervalSince1970: TimeInterval(lastActive))
    }

    var isArchived: Bool { archived != nil }
}

// MARK: - Pulsar Inbox Message (`pulsar agent inbox --everyone --json`)

struct PulsarMessage: Identifiable, Codable, Hashable {
    let id: String
    let at: Int
    let from: String
    let to: String
    let text: String
    let re: String?
    let job: String?
    let auto: Bool?
    let announce: Bool?
    let read: Bool
    let deleted: Int?

    var date: Date {
        Date(timeIntervalSince1970: TimeInterval(at))
    }

    var isDeleted: Bool { deleted != nil }
}

// MARK: - Unified Diff Parser (`pulsar agent diff <session>`)

struct DiffFile: Identifiable, Hashable {
    let id: String
    let path: String
    let hunks: [DiffHunk]

    var additions: Int {
        hunks.flatMap(\.lines).filter { $0.kind == .added }.count
    }

    var deletions: Int {
        hunks.flatMap(\.lines).filter { $0.kind == .removed }.count
    }
}

struct DiffHunk: Identifiable, Hashable {
    let id: String
    let header: String
    let lines: [DiffLine]
}

struct DiffLine: Identifiable, Hashable {
    enum Kind: Hashable {
        case context
        case added
        case removed
    }

    let id: String
    let kind: Kind
    let oldLine: Int?
    let newLine: Int?
    let text: String
}

enum UnifiedDiffParser {
    static func parse(_ raw: String) -> [DiffFile] {
        var files: [DiffFile] = []
        var currentPath: String?
        var currentHunks: [DiffHunk] = []
        var currentHunkHeader: String?
        var currentLines: [DiffLine] = []
        var oldNum = 0
        var newNum = 0
        var lineIndex = 0

        func flushHunk() {
            if let header = currentHunkHeader {
                currentHunks.append(DiffHunk(
                    id: "\(currentPath ?? "")-\(currentHunks.count)",
                    header: header,
                    lines: currentLines
                ))
            }
            currentHunkHeader = nil
            currentLines = []
        }

        func flushFile() {
            flushHunk()
            if let path = currentPath, !currentHunks.isEmpty {
                files.append(DiffFile(id: path, path: path, hunks: currentHunks))
            }
            currentPath = nil
            currentHunks = []
        }

        for line in raw.components(separatedBy: .newlines) {
            if line.hasPrefix("diff --git ") {
                flushFile()
                let parts = line.split(separator: " ")
                if let bPart = parts.last {
                    currentPath = String(bPart.hasPrefix("b/") ? bPart.dropFirst(2) : bPart)
                }
            } else if line.hasPrefix("+++ b/") {
                currentPath = String(line.dropFirst(6))
            } else if line.hasPrefix("@@ ") {
                flushHunk()
                currentHunkHeader = line
                (oldNum, newNum) = parseHunkStarts(line)
            } else if currentHunkHeader != nil {
                lineIndex += 1
                if line.hasPrefix("+") && !line.hasPrefix("+++") {
                    currentLines.append(DiffLine(
                        id: "l-\(lineIndex)",
                        kind: .added,
                        oldLine: nil,
                        newLine: newNum,
                        text: String(line.dropFirst())
                    ))
                    newNum += 1
                } else if line.hasPrefix("-") && !line.hasPrefix("---") {
                    currentLines.append(DiffLine(
                        id: "l-\(lineIndex)",
                        kind: .removed,
                        oldLine: oldNum,
                        newLine: nil,
                        text: String(line.dropFirst())
                    ))
                    oldNum += 1
                } else if line.hasPrefix(" ") {
                    currentLines.append(DiffLine(
                        id: "l-\(lineIndex)",
                        kind: .context,
                        oldLine: oldNum,
                        newLine: newNum,
                        text: String(line.dropFirst())
                    ))
                    oldNum += 1
                    newNum += 1
                }
            }
        }
        flushFile()
        return files
    }

    private static func parseHunkStarts(_ header: String) -> (Int, Int) {
        // Format: @@ -oldStart,oldCount +newStart,newCount @@
        let parts = header.split(separator: " ")
        var oldStart = 1
        var newStart = 1
        for part in parts {
            if part.hasPrefix("-") {
                let num = part.dropFirst().split(separator: ",").first
                oldStart = Int(num ?? "1") ?? 1
            } else if part.hasPrefix("+") {
                let num = part.dropFirst().split(separator: ",").first
                newStart = Int(num ?? "1") ?? 1
            }
        }
        return (oldStart, newStart)
    }
}
