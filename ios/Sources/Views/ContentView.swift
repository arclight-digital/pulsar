import SwiftUI

struct ContentView: View {
    @EnvironmentObject private var appState: AppState
    @State private var showingHostEditor = false
    @State private var editingHost: HostConfig?
    @State private var showingNewSession = false

    var body: some View {
        NavigationSplitView {
            sidebar
        } detail: {
            if let host = appState.selectedHost, let session = appState.selectedSession {
                SessionDetailView(host: host, session: session)
                    .id("\(host.id)-\(session.name)")
            } else {
                ContentUnavailableView(
                    "No Session Selected",
                    systemImage: "terminal",
                    description: Text("Pick a Pulsar session from the sidebar or start a new one.")
                )
            }
        }
        .task(id: appState.selectedHostID) {
            await appState.refresh()
        }
        .sheet(isPresented: $showingHostEditor) {
            HostEditorView(existing: editingHost) { saved in
                appState.saveHost(saved)
            }
        }
        .sheet(isPresented: $showingNewSession) {
            if let host = appState.selectedHost {
                NewSessionSheet(host: host)
            }
        }
    }

    private var sidebar: some View {
        List(selection: $appState.selectedSessionName) {
            Section("Machine") {
                Picker("Host", selection: $appState.selectedHostID) {
                    ForEach(appState.hosts) { host in
                        Text(host.label).tag(Optional(host.id))
                    }
                }
                .pickerStyle(.menu)

                if let host = appState.selectedHost, !host.isDemo {
                    Button {
                        editingHost = host
                        showingHostEditor = true
                    } label: {
                        Label("\(host.username)@\(host.hostname)", systemImage: "server.rack")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    }
                }
            }

            if let error = appState.errorMessage {
                Section {
                    Label(error, systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(.red)
                        .font(.footnote)
                }
            }

            let grouped = Dictionary(grouping: appState.sessions, by: \.projectName)
            ForEach(grouped.keys.sorted(), id: \.self) { project in
                Section(project) {
                    ForEach(grouped[project] ?? []) { session in
                        SessionRow(session: session)
                            .tag(session.name)
                    }
                }
            }
        }
        .navigationTitle("Pulsar")
        .refreshable {
            await appState.refresh()
        }
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                Button {
                    showingNewSession = true
                } label: {
                    Image(systemName: "plus.rectangle.on.rectangle")
                }
                .disabled(appState.selectedHost == nil)
                .help("New Agent Session")

                Button {
                    editingHost = nil
                    showingHostEditor = true
                } label: {
                    Image(systemName: "desktopcomputer.badge.plus")
                }
                .help("Add Pulsar Machine")
            }
        }
    }
}

private struct SessionRow: View {
    let session: PulsarSession

    var body: some View {
        HStack(spacing: 10) {
            Circle()
                .fill(statusColor)
                .frame(width: 9, height: 9)

            VStack(alignment: .leading, spacing: 2) {
                Text(session.displayTitle)
                    .font(.body.weight(.medium))
                    .lineLimit(1)
                HStack(spacing: 6) {
                    if let agent = session.agent {
                        Text(agent)
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                    }
                    if session.sandbox == "on" {
                        Image(systemName: "lock.shield")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                    if let date = session.lastActiveDate {
                        Text(date, style: .relative)
                            .font(.caption2)
                            .foregroundStyle(.tertiary)
                    }
                }
            }

            Spacer()

            if session.staged > 0 {
                Text("\(session.staged)")
                    .font(.caption2.bold())
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(.blue.opacity(0.2), in: Capsule())
                    .foregroundStyle(.blue)
            }
        }
        .padding(.vertical, 2)
    }

    private var statusColor: Color {
        switch session.state {
        case .running: return .green
        case .waiting: return .orange
        case .ended: return .secondary
        }
    }
}
