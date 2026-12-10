import SwiftUI

struct ContentView: View {
    @EnvironmentObject private var appState: AppState
    @State private var hostSheet: HostSheet?
    @State private var showingNewSession = false

    var body: some View {
        NavigationSplitView {
            sidebar
        } detail: {
            if let host = appState.selectedHost, let session = appState.selectedSession {
                SessionDetailView(host: host, session: session)
                    .id("\(host.id)-\(session.name)")
            } else {
                ZStack {
                    PulsarBackdrop()
                    VStack(spacing: 14) {
                        Image("AgentsGlyph")
                            .resizable()
                            .scaledToFit()
                            .frame(width: 120)
                        Text("No session selected")
                            .font(.pulsarDisplay(.title2, size: 22).weight(.semibold))
                        Text("Pick a session from the list or start a new one.")
                            .font(.subheadline)
                            .foregroundStyle(PulsarPalette.muted)
                    }
                    .padding()
                }
            }
        }
        .task(id: appState.selectedHostID) {
            await appState.refresh()
        }
        // one value carries what the sheet needs, so it never opens on a stale code
        .sheet(item: $hostSheet) { sheet in
            HostEditorView(existing: sheet.host, initialCode: sheet.code, existingHosts: appState.hosts) { saved in
                appState.saveHost(saved)
            }
        }
        #if DEBUG
        // `-pairCode <pulsar-pair://…>` at launch, as if the Camera opened it
        // (the simulator has no camera, and simctl can't accept the prompt)
        .onAppear {
            if let code = UserDefaults.standard.string(forKey: "pairCode") {
                hostSheet = .add(code: code)
            }
        }
        #endif
        // a pairing code the Camera opened
        .onOpenURL { url in
            guard url.scheme == PairingCode.scheme else { return }
            hostSheet = .add(code: url.absoluteString)
        }
        .sheet(isPresented: $showingNewSession) {
            if let host = appState.selectedHost {
                NewSessionSheet(host: host)
            }
        }
    }

    private var sidebar: some View {
        List(selection: $appState.selectedSessionName) {
            Section {
                MachineStrip(
                    hosts: appState.hosts,
                    selectedID: $appState.selectedHostID,
                    onEdit: { host in
                        hostSheet = .edit(host)
                    },
                    onAdd: {
                        hostSheet = .add(code: nil)
                    }
                )
                .listRowBackground(Color.clear)
                .listRowInsets(EdgeInsets(top: 4, leading: 0, bottom: 4, trailing: 0))
            }

            if let error = appState.errorMessage {
                Section {
                    Label(error, systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(PulsarPalette.red)
                        .font(.footnote)
                }
                .listRowBackground(Color.clear)
            }

            if appState.sessions.isEmpty && !appState.isLoading && appState.errorMessage == nil {
                Section {
                    Text("No sessions on this machine. Start one with the new session button.")
                        .font(.footnote)
                        .foregroundStyle(PulsarPalette.muted)
                }
                .listRowBackground(Color.clear)
            }

            let grouped = Dictionary(grouping: appState.sessions, by: \.projectName)
            ForEach(grouped.keys.sorted(), id: \.self) { project in
                Section {
                    ForEach(grouped[project] ?? []) { session in
                        SessionRow(session: session)
                            .tag(session.name)
                            .listRowSeparator(.hidden)
                            .listRowBackground(
                                RoundedRectangle(cornerRadius: 14, style: .continuous)
                                    .fill(PulsarPalette.card.opacity(0.55))
                                    .padding(.vertical, 2)
                            )
                    }
                } header: {
                    Text(project)
                        .font(.pulsarMono(.caption, size: 12).weight(.semibold))
                        .foregroundStyle(PulsarPalette.peri)
                        .textCase(nil)
                }
            }
        }
        .listStyle(.insetGrouped)
        .pulsarListGround()
        .navigationTitle("Pulsar Agents")
        .refreshable {
            await appState.refresh()
        }
        .toolbar {
            ToolbarItem(placement: .topBarLeading) {
                Image("AgentsGlyph")
                    .resizable()
                    .scaledToFit()
                    .frame(height: 20)
                    .accessibilityHidden(true)
            }
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    showingNewSession = true
                } label: {
                    Label("New session", systemImage: "plus.bubble")
                }
                .disabled(appState.selectedHost == nil)
            }
        }
    }
}

/// One glass chip per machine; tap to switch, long-press to edit.
private struct MachineStrip: View {
    let hosts: [HostConfig]
    @Binding var selectedID: UUID?
    let onEdit: (HostConfig) -> Void
    let onAdd: () -> Void

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            PulsarGlassGroup(spacing: 10) {
                HStack(spacing: 10) {
                    ForEach(hosts) { host in
                        chip(host)
                    }
                    Button(action: onAdd) {
                        Label("Add machine", systemImage: "plus")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(PulsarPalette.accent)
                            .padding(.horizontal, 14)
                            .padding(.vertical, 18)
                            .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .pulsarGlass(in: Capsule(), interactive: true)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 6)
            }
        }
    }

    private func chip(_ host: HostConfig) -> some View {
        let selected = host.id == selectedID
        return Button {
            selectedID = host.id
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                Label(host.label, systemImage: host.isDemo ? "sparkles" : "desktopcomputer")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(selected ? PulsarPalette.star : PulsarPalette.muted)
                Text(host.isDemo ? "sample data" : "\(host.username)@\(host.hostname)")
                    .font(.pulsarMono(.caption2, size: 11))
                    .foregroundStyle(PulsarPalette.muted)
                    .lineLimit(1)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 9)
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .pulsarGlass(in: Capsule(), tint: selected ? PulsarPalette.accent.opacity(0.35) : nil, interactive: true)
        .overlay(
            Capsule().strokeBorder(selected ? PulsarPalette.accent.opacity(0.7) : .clear, lineWidth: 1)
        )
        .contextMenu {
            if !host.isDemo {
                Button("Edit machine", systemImage: "pencil") { onEdit(host) }
            }
        }
    }
}

private struct SessionRow: View {
    let session: PulsarSession

    var body: some View {
        HStack(spacing: 12) {
            StatusOrb(state: session.state)

            VStack(alignment: .leading, spacing: 3) {
                Text(session.displayTitle)
                    .font(.body.weight(.medium))
                    .foregroundStyle(PulsarPalette.star)
                    .lineLimit(1)
                HStack(spacing: 6) {
                    if let agent = session.agent {
                        Text(agent)
                            .font(.pulsarMono(.caption, size: 12))
                            .foregroundStyle(PulsarPalette.peri)
                    }
                    if session.sandbox == "on" {
                        Image(systemName: "lock.shield")
                            .font(.caption2)
                            .foregroundStyle(PulsarPalette.muted)
                            .accessibilityLabel("Sandboxed")
                    }
                    if let date = session.lastActiveDate {
                        Text(date, style: .relative)
                            .font(.caption2)
                            .foregroundStyle(PulsarPalette.muted)
                    }
                }
            }

            Spacer()

            if session.staged > 0 {
                Text("\(session.staged)")
                    .font(.pulsarMono(.caption2, size: 11).weight(.bold))
                    .foregroundStyle(PulsarPalette.accent)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .pulsarGlass(in: Capsule(), tint: PulsarPalette.accent.opacity(0.2))
                    .accessibilityLabel("\(session.staged) staged messages")
            }
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
        .accessibilityValue(session.state.label)
    }
}

/// A session's state as a filled dot with a ring, never an edge bar (DESIGN.md).
struct StatusOrb: View {
    let state: PulsarSession.SessionState

    var body: some View {
        ZStack {
            Circle()
                .fill(state.tint.opacity(state == .ended ? 0 : 0.22))
                .frame(width: 18, height: 18)
            Circle()
                .strokeBorder(state.tint.opacity(0.6), lineWidth: 1)
                .frame(width: 18, height: 18)
            Circle()
                .fill(state.tint)
                .frame(width: 8, height: 8)
                .shadow(color: state == .ended ? .clear : state.tint.opacity(0.8), radius: 4)
        }
        .accessibilityHidden(true)
    }
}

/// The Add machine or Edit machine sheet, and what it opens with.
private enum HostSheet: Identifiable {
    case add(code: String?)
    case edit(HostConfig)

    var id: String {
        switch self {
        case .add(let code): return "add-\(code ?? "")"
        case .edit(let host): return "edit-\(host.id)"
        }
    }

    var host: HostConfig? {
        if case .edit(let host) = self { return host }
        return nil
    }

    var code: String? {
        if case .add(let code) = self { return code }
        return nil
    }
}
