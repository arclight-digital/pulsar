import SwiftUI

@main
struct PulsarAgentsApp: App {
    @StateObject private var appState = AppState()

    init() {
        PulsarFonts.register()
    }

    var body: some Scene {
        WindowGroup {
            ContentView()
                .environmentObject(appState)
                .tint(PulsarPalette.accent)
        }
    }
}

@MainActor
final class AppState: ObservableObject {
    @Published var hosts: [HostConfig] = []
    @Published var selectedHostID: UUID?
    @Published var destination: SidebarDestination?
    @Published var sessions: [PulsarSession] = []
    @Published var archivedSessions: [PulsarSession] = []
    @Published var messages: [PulsarMessage] = []
    @Published var connectionStates: [UUID: HostConnectionState] = [:]
    @Published var isLoading: Bool = false
    @Published var errorMessage: String?
    @Published var toastMessage: String?

    /// Text queued by Inbox ("Paste into prompt") or Diff ("Paste into terminal")
    /// to be delivered to a live session's terminal as soon as it is active.
    @Published var pendingTerminalText: [String: String] = [:]

    private var clients: [UUID: any PulsarTransport] = [:]
    private var toastTask: Task<Void, Never>?
    private let hostsKey = "pulsar.ios.hosts.v1"

    init() {
        loadHosts()
        if selectedHostID == nil {
            selectedHostID = hosts.first?.id
        }
    }

    var selectedHost: HostConfig? {
        hosts.first { $0.id == selectedHostID }
    }

    var selectedSession: PulsarSession? {
        guard case .session(let name) = destination else { return nil }
        return sessions.first { $0.name == name } ?? archivedSessions.first { $0.name == name }
    }

    var waitingSessions: [PulsarSession] {
        sessions.filter { $0.state == .waiting }
    }

    var waitingMessages: [PulsarMessage] {
        messages.filter(\.isWaiting)
    }

    /// Unique project directories from known sessions, for quick-pick chips in New Session.
    var recentDirectories: [String] {
        var seen = Set<String>()
        var result: [String] = []
        for s in sessions + archivedSessions {
            guard let dir = s.project ?? s.dir, !dir.isEmpty else { continue }
            if seen.insert(dir).inserted {
                result.append(dir)
            }
        }
        return Array(result.prefix(6))
    }

    func connectionState(for host: HostConfig) -> HostConnectionState {
        if host.isDemo { return .connected }
        return connectionStates[host.id] ?? .idle
    }

    func transport(for host: HostConfig) -> any PulsarTransport {
        if let existing = clients[host.id] { return existing }
        let client: any PulsarTransport = host.isDemo
            ? DemoPulsarClient()
            : SSHPulsarClient(host: host)
        clients[host.id] = client
        return client
    }

    func refresh(silent: Bool = false) async {
        guard let host = selectedHost else {
            sessions = []
            archivedSessions = []
            messages = []
            return
        }
        if !silent {
            isLoading = true
            errorMessage = nil
            if !host.isDemo {
                connectionStates[host.id] = .connecting
            }
        }
        defer {
            if !silent { isLoading = false }
        }

        let client = transport(for: host)
        do {
            async let fetchedSessions = client.listSessions()
            async let fetchedMessages = client.listInbox()
            let (allSessions, allMessages) = try await (fetchedSessions, fetchedMessages)

            self.sessions = allSessions
                .filter { !$0.isArchived }
                .sorted { lhs, rhs in
                    if lhs.sortPriority != rhs.sortPriority { return lhs.sortPriority < rhs.sortPriority }
                    return (lhs.lastActive ?? 0) > (rhs.lastActive ?? 0)
                }
            self.archivedSessions = allSessions
                .filter(\.isArchived)
                .sorted { ($0.archived ?? 0) > ($1.archived ?? 0) }
            self.messages = allMessages
                .filter { !$0.isDeleted }
                .sorted { $0.at > $1.at }

            connectionStates[host.id] = .connected
            errorMessage = nil

            // Clear a session selection that no longer exists, without auto-pushing on iPhone.
            if case .session(let name) = destination,
               !allSessions.contains(where: { $0.name == name }) {
                destination = nil
            }
        } catch {
            connectionStates[host.id] = .failed(error.localizedDescription)
            if !silent {
                self.errorMessage = error.localizedDescription
            }
        }
    }

    func showToast(_ message: String) {
        toastTask?.cancel()
        withAnimation(.spring(duration: 0.25)) {
            toastMessage = message
        }
        toastTask = Task {
            try? await Task.sleep(for: .seconds(2.2))
            guard !Task.isCancelled else { return }
            withAnimation(.easeOut(duration: 0.25)) {
                toastMessage = nil
            }
        }
    }

    func jumpToNextWaiting() {
        let waiting = waitingSessions
        guard !waiting.isEmpty else { return }
        PulsarHaptics.selection()
        if case .session(let current) = destination,
           let idx = waiting.firstIndex(where: { $0.name == current }) {
            let next = waiting[(idx + 1) % waiting.count]
            destination = .session(next.name)
        } else {
            destination = .session(waiting[0].name)
        }
    }

    func queueTerminalPaste(session: String, text: String) {
        pendingTerminalText[session] = text
        destination = .session(session)
        let label = sessions.first(where: { $0.name == session })?.displayTitle ?? session
        PulsarHaptics.success()
        showToast("Pasted into \(label)")
    }

    func consumeTerminalPaste(for session: String) -> String? {
        pendingTerminalText.removeValue(forKey: session)
    }

    // MARK: - Session & Inbox Mutations

    func stopSession(_ session: PulsarSession) async {
        guard let host = selectedHost else { return }
        do {
            try await transport(for: host).stopSession(name: session.name)
            PulsarHaptics.warning()
            showToast("Stopped \(session.displayTitle)")
            await refresh(silent: true)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func archiveSession(_ session: PulsarSession) async {
        guard let host = selectedHost else { return }
        do {
            try await transport(for: host).archiveSession(name: session.name)
            PulsarHaptics.tap()
            if case .session(let name) = destination, name == session.name {
                destination = nil
            }
            showToast("Archived \(session.displayTitle)")
            await refresh(silent: true)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func unarchiveSession(_ session: PulsarSession) async {
        guard let host = selectedHost else { return }
        do {
            try await transport(for: host).unarchiveSession(name: session.name)
            PulsarHaptics.tap()
            showToast("Restored \(session.displayTitle)")
            await refresh(silent: true)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func renameSession(_ session: PulsarSession, title: String) async {
        guard let host = selectedHost else { return }
        do {
            try await transport(for: host).renameSession(name: session.name, title: title)
            PulsarHaptics.success()
            showToast(title.isEmpty ? "Reset session title" : "Renamed to \(title)")
            await refresh(silent: true)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func markMessagesRead(_ ids: [String], read: Bool) async {
        guard let host = selectedHost, !ids.isEmpty else { return }
        do {
            try await transport(for: host).markMessagesRead(ids: ids, read: read)
            PulsarHaptics.tap()
            await refresh(silent: true)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func deleteMessages(_ ids: [String]) async {
        guard let host = selectedHost, !ids.isEmpty else { return }
        do {
            try await transport(for: host).deleteMessages(ids: ids)
            PulsarHaptics.tap()
            showToast(ids.count == 1 ? "Moved to Trash" : "Moved \(ids.count) to Trash")
            await refresh(silent: true)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func takeAndPasteMessage(_ message: PulsarMessage) async {
        guard let host = selectedHost else { return }
        do {
            let formatted = try await transport(for: host).takeMessage(session: message.to, id: message.id)
            let payload = formatted.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? message.text : formatted
            queueTerminalPaste(session: message.to, text: payload)
            await refresh(silent: true)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    // MARK: - Hosts

    func saveHost(_ host: HostConfig) {
        if let idx = hosts.firstIndex(where: { $0.id == host.id }) {
            hosts[idx] = host
        } else {
            hosts.append(host)
        }
        clients.removeValue(forKey: host.id)
        connectionStates[host.id] = .idle
        persistHosts()
        selectedHostID = host.id
        destination = nil
        Task { await refresh() }
    }

    func deleteHost(_ host: HostConfig) {
        guard !host.isDemo else { return }
        hosts.removeAll { $0.id == host.id }
        clients.removeValue(forKey: host.id)
        connectionStates.removeValue(forKey: host.id)
        persistHosts()
        if selectedHostID == host.id {
            selectedHostID = hosts.first?.id
            destination = nil
            Task { await refresh() }
        }
    }

    // MARK: - Persistence

    private func loadHosts() {
        if let data = UserDefaults.standard.data(forKey: hostsKey),
           let decoded = try? JSONDecoder().decode([HostConfig].self, from: data),
           !decoded.isEmpty {
            hosts = decoded
        } else {
            hosts = [.demo]
        }
    }

    private func persistHosts() {
        if let data = try? JSONEncoder().encode(hosts) {
            UserDefaults.standard.set(data, forKey: hostsKey)
        }
    }
}
