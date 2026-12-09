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
    @Published var selectedSessionName: String?
    @Published var sessions: [PulsarSession] = []
    @Published var messages: [PulsarMessage] = []
    @Published var isLoading: Bool = false
    @Published var errorMessage: String?

    private var clients: [UUID: any PulsarTransport] = [:]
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
        sessions.first { $0.name == selectedSessionName }
    }

    func transport(for host: HostConfig) -> any PulsarTransport {
        if let existing = clients[host.id] { return existing }
        let client: any PulsarTransport = host.isDemo
            ? DemoPulsarClient()
            : SSHPulsarClient(host: host)
        clients[host.id] = client
        return client
    }

    func refresh() async {
        guard let host = selectedHost else {
            sessions = []
            messages = []
            return
        }
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }

        let client = transport(for: host)
        do {
            async let fetchedSessions = client.listSessions()
            async let fetchedMessages = client.listInbox()
            let (s, m) = try await (fetchedSessions, fetchedMessages)
            self.sessions = s.filter { !$0.isArchived }
            self.messages = m.filter { !$0.isDeleted }
            // Clear a selection that went away; don't pick one, or an iPhone
            // opens straight into a session instead of the list.
            if let name = selectedSessionName, !self.sessions.contains(where: { $0.name == name }) {
                selectedSessionName = nil
            }
        } catch {
            self.errorMessage = error.localizedDescription
        }
    }

    func saveHost(_ host: HostConfig) {
        if let idx = hosts.firstIndex(where: { $0.id == host.id }) {
            hosts[idx] = host
        } else {
            hosts.append(host)
        }
        clients.removeValue(forKey: host.id)
        persistHosts()
        selectedHostID = host.id
        Task { await refresh() }
    }

    func deleteHost(_ host: HostConfig) {
        guard !host.isDemo else { return }
        hosts.removeAll { $0.id == host.id }
        clients.removeValue(forKey: host.id)
        persistHosts()
        if selectedHostID == host.id {
            selectedHostID = hosts.first?.id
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
