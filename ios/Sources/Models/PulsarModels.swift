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

enum HostConnectionState: Equatable {
    case idle
    case connecting
    case connected
    case failed(String)
}

enum SidebarDestination: Hashable {
    case inbox
    case session(String)
}

// MARK: - Pulsar Session (`pulsar agent sessions --json`)

struct SessionUsage: Codable, Hashable {
    let context: Double?
    let model: String?
    let mode: String?

    init(context: Double? = nil, model: String? = nil, mode: String? = nil) {
        self.context = context
        self.model = model
        self.mode = mode
    }

    enum CodingKeys: String, CodingKey {
        case context, model, mode
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        context = try container.decodeIfPresent(Double.self, forKey: .context)
        model = try container.decodeIfPresent(String.self, forKey: .model)
        if let str = try? container.decodeIfPresent(String.self, forKey: .mode) {
            mode = str
        } else if let obj = try? container.decodeIfPresent([String: String?].self, forKey: .mode) {
            let parts = [obj["approval"] ?? nil, obj["sandbox"] ?? nil].compactMap { $0 }.filter { !$0.isEmpty }
            mode = parts.isEmpty ? nil : parts.joined(separator: " · ")
        } else {
            mode = nil
        }
    }

    /// Concise model name matching desktop Pulsar Agents' `logic::model_name`.
    var shortModelName: String? {
        guard let raw = model?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
            return nil
        }
        if raw.hasPrefix("claude-") {
            let parts = raw.dropFirst("claude-".count).split(separator: "-")
            if parts.count >= 3, let major = Int(parts[1]), let minor = Int(parts[2]) {
                return "\(parts[0].capitalized) \(major).\(minor)"
            }
            if parts.count >= 2, let major = Int(parts[1]) {
                return "\(parts[0].capitalized) \(major)"
            }
        }
        return raw
    }

    /// Human-readable permission mode matching desktop Pulsar Agents' `mode_label`.
    var modeInfo: (label: String, warn: Bool)? {
        guard let raw = mode?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
            return nil
        }
        switch raw {
        case "default": return ("Asks first", false)
        case "acceptEdits": return ("Edits without asking", false)
        case "plan": return ("Plan only", false)
        case "auto": return ("Auto", false)
        case "bypassPermissions", "dontAsk": return ("Never asks", true)
        default:
            let lower = raw.lowercased()
            let warn = lower.contains("never") || lower.contains("danger") || lower.contains("bypass")
            return (raw, warn)
        }
    }

    /// Approximate context window matching `pulsar-gui`'s `context_window`.
    var contextWindow: Double? {
        guard let model = model?.lowercased(), !model.isEmpty else { return nil }
        if model.contains("1m") || model.contains("gemini") { return 1_000_000 }
        if model.contains("codex") || model.contains("gpt-5") || model.contains("o3") { return 272_000 }
        if model.contains("claude") || model.contains("opus") || model.contains("sonnet") || model.contains("haiku") {
            return 200_000
        }
        return 200_000
    }

    /// 0...100 percentage of context used, if available.
    var contextPercent: Double? {
        guard let context, context > 0, let window = contextWindow, window > 0 else { return nil }
        return min(100.0, (context / window) * 100.0)
    }

    var formattedContext: String? {
        guard let context, context > 0 else { return nil }
        return Self.formatTokens(context)
    }

    var formattedContextWindow: String? {
        guard let window = contextWindow, window > 0 else { return nil }
        return Self.formatTokens(window)
    }

    private static func formatTokens(_ n: Double) -> String {
        if n >= 1_000_000 {
            if n.truncatingRemainder(dividingBy: 1_000_000) == 0 {
                return "\(Int(n / 1_000_000))M"
            }
            return String(format: "%.1fM", n / 1_000_000)
        }
        if n >= 1_000 {
            return String(format: "%.0fk", n / 1_000)
        }
        return "\(Int(n))"
    }
}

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
    let usage: SessionUsage?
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
        case name, agent, state, started, dir, conversation, snapshots, usage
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

    /// Seed for the deterministic geometric icon (matches desktop Agents app).
    var iconSeed: String {
        if let icon, !icon.isEmpty { return icon }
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

    var startedDate: Date? {
        guard let started else { return nil }
        return Date(timeIntervalSince1970: TimeInterval(started))
    }

    var isArchived: Bool { archived != nil }

    var isWorktree: Bool {
        if let worktreeOf, !worktreeOf.isEmpty { return true }
        return false
    }

    var isSandboxed: Bool { sandbox == "on" }

    /// Matches desktop Pulsar Agents' phrasing ("Needs you" vs "Your turn").
    var statusPhrase: String {
        switch state {
        case .waiting:
            return waitingFor == "Notification" ? "Needs you" : "Your turn"
        case .running:
            return "Running"
        case .ended:
            return "Stopped"
        }
    }

    /// Priority order for sorting within a project: waiting first, then running, then ended.
    var sortPriority: Int {
        switch state {
        case .waiting: return 0
        case .running: return 1
        case .ended: return 2
        }
    }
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

    var isWaiting: Bool { !read && !isDeleted }

    var senderLabel: String {
        from.isEmpty ? "you" : from
    }
}

// MARK: - Unified Diff Parser (`pulsar agent diff <session>`)

struct DiffFile: Identifiable, Hashable {
    let id: String
    let path: String
    let hunks: [DiffHunk]

    var fileName: String {
        path.split(separator: "/").last.map(String.init) ?? path
    }

    var directoryPath: String {
        guard let slash = path.lastIndex(of: "/") else { return "" }
        return String(path[..<slash])
    }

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
