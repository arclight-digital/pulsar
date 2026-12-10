import SwiftUI

struct ContentView: View {
    @EnvironmentObject private var appState: AppState
    @Environment(\.scenePhase) private var scenePhase

    @State private var hostSheet: HostSheet?
    @State private var showingNewSession = false
    @State private var searchText = ""
    @State private var showArchived = false
    @State private var renamingSession: PulsarSession?
    @State private var renameDraft = ""

    var body: some View {
        NavigationSplitView {
            sidebar
        } detail: {
            detailContent
        }
        .overlay(alignment: .top) {
            if let toast = appState.toastMessage {
                PulsarToastBanner(text: toast)
                    .padding(.top, 8)
            }
        }
        .task(id: appState.selectedHostID) {
            await appState.refresh()
        }
        // Gentle foreground polling so session states & inbox stay live.
        .task(id: "\(appState.selectedHostID?.uuidString ?? "")-\(scenePhase)") {
            guard scenePhase == .active else { return }
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(12))
                guard !Task.isCancelled else { break }
                await appState.refresh(silent: true)
            }
        }
        .sheet(item: $hostSheet) { sheet in
            HostEditorView(
                existing: sheet.host,
                initialCode: sheet.code,
                existingHosts: appState.hosts,
                onSave: { saved in appState.saveHost(saved) },
                onDelete: sheet.host.map { h in { appState.deleteHost(h) } }
            )
        }
        #if DEBUG
        .onAppear {
            if let code = UserDefaults.standard.string(forKey: "pairCode") {
                hostSheet = .add(code: code)
            }
        }
        #endif
        .onOpenURL { url in
            guard url.scheme == PairingCode.scheme else { return }
            hostSheet = .add(code: url.absoluteString)
        }
        .sheet(isPresented: $showingNewSession) {
            if let host = appState.selectedHost {
                NewSessionSheet(host: host)
            }
        }
        .alert("Rename session", isPresented: Binding(
            get: { renamingSession != nil },
            set: { if !$0 { renamingSession = nil } }
        )) {
            TextField("Title", text: $renameDraft)
            Button("Cancel", role: .cancel) { renamingSession = nil }
            Button("Save") {
                if let session = renamingSession {
                    let title = renameDraft.trimmingCharacters(in: .whitespacesAndNewlines)
                    Task { await appState.renameSession(session, title: title) }
                }
                renamingSession = nil
            }
        } message: {
            if let session = renamingSession {
                Text("Shown in the sidebar for \(session.name).")
            }
        }
    }

    @ViewBuilder
    private var detailContent: some View {
        switch appState.destination {
        case .inbox:
            if let host = appState.selectedHost {
                GlobalInboxView(host: host)
                    .id("inbox-\(host.id)")
            } else {
                emptyDetail
            }
        case .session:
            if let host = appState.selectedHost, let session = appState.selectedSession {
                SessionDetailView(host: host, session: session)
                    .id("\(host.id)-\(session.name)")
            } else {
                emptyDetail
            }
        case nil:
            emptyDetail
        }
    }

    private var emptyDetail: some View {
        ZStack {
            PulsarBackdrop()
            VStack(spacing: 14) {
                Image("AgentsGlyph")
                    .resizable()
                    .scaledToFit()
                    .frame(width: 96)
                    .opacity(0.9)
                Text("No session selected")
                    .font(.pulsarDisplay(.title2, size: 22).weight(.semibold))
                    .foregroundStyle(PulsarPalette.star)
                Text("Select a session or Inbox from the sidebar.")
                    .font(.subheadline)
                    .foregroundStyle(PulsarPalette.muted)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 280)

                if !appState.waitingSessions.isEmpty {
                    Button {
                        appState.jumpToNextWaiting()
                    } label: {
                        Label("Jump to waiting session", systemImage: "arrow.turn.down.right")
                            .font(.subheadline.weight(.semibold))
                    }
                    .pulsarGlassButton(prominent: true)
                    .padding(.top, 4)
                }
            }
            .padding()
        }
    }

    private var filteredSessions: [PulsarSession] {
        let q = searchText.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return appState.sessions }
        return appState.sessions.filter {
            $0.displayTitle.lowercased().contains(q)
                || $0.name.lowercased().contains(q)
                || $0.projectName.lowercased().contains(q)
                || ($0.agent?.lowercased().contains(q) ?? false)
        }
    }

    private var sidebar: some View {
        List(selection: $appState.destination) {
            // Machines strip
            Section {
                MachineStrip(
                    hosts: appState.hosts,
                    selectedID: $appState.selectedHostID,
                    stateFor: { appState.connectionState(for: $0) },
                    onEdit: { host in hostSheet = .edit(host) },
                    onDelete: { host in appState.deleteHost(host) },
                    onAdd: { hostSheet = .add(code: nil) }
                )
                .listRowBackground(Color.clear)
                .listRowInsets(EdgeInsets(top: 4, leading: 0, bottom: 4, trailing: 0))
            }

            // Attention / triage summary strip (matches desktop 26.12.1)
            if !appState.waitingSessions.isEmpty || !appState.waitingMessages.isEmpty {
                Section {
                    TriageStrip(
                        waitingCount: appState.waitingSessions.count,
                        messageCount: appState.waitingMessages.count,
                        onNextWaiting: { appState.jumpToNextWaiting() },
                        onOpenInbox: {
                            PulsarHaptics.selection()
                            appState.destination = .inbox
                        }
                    )
                    .listRowBackground(Color.clear)
                    .listRowInsets(EdgeInsets(top: 2, leading: 0, bottom: 2, trailing: 0))
                }
            }

            // Error banner
            if let error = appState.errorMessage {
                Section {
                    VStack(alignment: .leading, spacing: 8) {
                        Label(error, systemImage: "exclamationmark.triangle.fill")
                            .foregroundStyle(PulsarPalette.red)
                            .font(.footnote)
                        Button("Retry connection") {
                            Task { await appState.refresh() }
                        }
                        .font(.footnote.weight(.semibold))
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(PulsarPalette.red.opacity(0.12), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                }
                .listRowBackground(Color.clear)
                .listRowInsets(EdgeInsets(top: 4, leading: 0, bottom: 4, trailing: 0))
            }

            // Unified Inbox row (first item, matching desktop Agents app)
            if appState.selectedHost != nil {
                Section {
                    GlobalInboxRow(waitingCount: appState.waitingMessages.count, totalCount: appState.messages.count)
                        .tag(SidebarDestination.inbox)
                        .listRowSeparator(.hidden)
                        .listRowBackground(
                            RoundedRectangle(cornerRadius: 14, style: .continuous)
                                .fill(PulsarPalette.card.opacity(0.55))
                                .padding(.vertical, 2)
                        )
                }
            }

            // Empty state
            if filteredSessions.isEmpty && !appState.isLoading && appState.errorMessage == nil {
                Section {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(searchText.isEmpty ? "No active sessions" : "No sessions match \"\(searchText)\"")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(PulsarPalette.star)
                        Text(searchText.isEmpty ? "Start a session here or on this machine to follow its terminal and changes." : "Try a different session name, project, or agent.")
                            .font(.footnote)
                            .foregroundStyle(PulsarPalette.muted)
                    }
                    .padding(.vertical, 6)
                }
                .listRowBackground(Color.clear)
            }

            // Sessions grouped by project, sorted with waiting projects first
            let grouped = Dictionary(grouping: filteredSessions, by: \.projectName)
            let sortedProjects = grouped.keys.sorted { a, b in
                let aWaiting = (grouped[a] ?? []).contains { $0.state == .waiting }
                let bWaiting = (grouped[b] ?? []).contains { $0.state == .waiting }
                if aWaiting != bWaiting { return aWaiting }
                return a.localizedCaseInsensitiveCompare(b) == .orderedAscending
            }

            ForEach(sortedProjects, id: \.self) { project in
                Section {
                    ForEach(grouped[project] ?? []) { session in
                        SessionRow(session: session)
                            .tag(SidebarDestination.session(session.name))
                            .listRowSeparator(.hidden)
                            .listRowBackground(
                                RoundedRectangle(cornerRadius: 14, style: .continuous)
                                    .fill(PulsarPalette.card.opacity(0.58))
                                    .padding(.vertical, 2)
                            )
                            .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                                Button {
                                    Task { await appState.archiveSession(session) }
                                } label: {
                                    Label("Archive", systemImage: "archivebox")
                                }
                                .tint(PulsarPalette.violet)

                                if session.state != .ended {
                                    Button(role: .destructive) {
                                        Task { await appState.stopSession(session) }
                                    } label: {
                                        Label("Stop", systemImage: "stop.circle")
                                    }
                                    .tint(PulsarPalette.red)
                                }
                            }
                            .swipeActions(edge: .leading, allowsFullSwipe: true) {
                                Button {
                                    renameDraft = session.title ?? session.name
                                    renamingSession = session
                                } label: {
                                    Label("Rename", systemImage: "pencil")
                                }
                                .tint(PulsarPalette.peri)
                            }
                    }
                } header: {
                    HStack {
                        Text(project)
                            .font(.pulsarMono(.caption, size: 12).weight(.semibold))
                            .foregroundStyle(PulsarPalette.peri)
                            .textCase(nil)
                        Spacer()
                        Text("\(grouped[project]?.count ?? 0)")
                            .font(.pulsarMono(.caption2, size: 11))
                            .foregroundStyle(PulsarPalette.muted)
                    }
                }
            }

            // Archived disclosure
            if !appState.archivedSessions.isEmpty && searchText.isEmpty {
                Section {
                    DisclosureGroup(isExpanded: $showArchived) {
                        ForEach(appState.archivedSessions) { session in
                            SessionRow(session: session)
                                .tag(SidebarDestination.session(session.name))
                                .listRowSeparator(.hidden)
                                .listRowBackground(
                                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                                        .fill(PulsarPalette.card.opacity(0.35))
                                        .padding(.vertical, 2)
                                )
                                .swipeActions(edge: .trailing) {
                                    Button {
                                        Task { await appState.unarchiveSession(session) }
                                    } label: {
                                        Label("Restore", systemImage: "tray.and.arrow.up")
                                    }
                                    .tint(PulsarPalette.accent)
                                }
                        }
                    } label: {
                        Label("Archived (\(appState.archivedSessions.count))", systemImage: "archivebox")
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(PulsarPalette.muted)
                    }
                    .listRowBackground(Color.clear)
                }
            }
        }
        .listStyle(.insetGrouped)
        .pulsarListGround()
        .searchable(text: $searchText, placement: .navigationBarDrawer(displayMode: .automatic), prompt: "Sessions, projects, agents")
        .navigationTitle("Pulsar Agents")
        .refreshable {
            PulsarHaptics.tap()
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
                    PulsarHaptics.tap()
                    showingNewSession = true
                } label: {
                    Label("New session", systemImage: "plus.bubble")
                }
                .disabled(appState.selectedHost == nil)
            }
        }
    }
}

// MARK: - Triage / Attention Strip

private struct TriageStrip: View {
    let waitingCount: Int
    let messageCount: Int
    let onNextWaiting: () -> Void
    let onOpenInbox: () -> Void

    var body: some View {
        PulsarGlassGroup(spacing: 8) {
            HStack(spacing: 8) {
                if waitingCount > 0 {
                    Button(action: onNextWaiting) {
                        HStack(spacing: 6) {
                            Circle()
                                .fill(PulsarPalette.accent)
                                .frame(width: 7, height: 7)
                            Text("\(waitingCount) waiting")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(PulsarPalette.star)
                            Image(systemName: "arrow.right")
                                .font(.caption2.weight(.bold))
                                .foregroundStyle(PulsarPalette.accent)
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 9)
                        .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .pulsarGlass(in: Capsule(), tint: PulsarPalette.accent.opacity(0.24), interactive: true)
                    .overlay(Capsule().strokeBorder(PulsarPalette.accent.opacity(0.45), lineWidth: 1))
                }

                if messageCount > 0 {
                    Button(action: onOpenInbox) {
                        HStack(spacing: 6) {
                            Image(systemName: "tray.full.fill")
                                .font(.caption)
                                .foregroundStyle(PulsarPalette.violet)
                            Text(messageCount == 1 ? "1 message" : "\(messageCount) messages")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(PulsarPalette.star)
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 9)
                        .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .pulsarGlass(in: Capsule(), tint: PulsarPalette.violet.opacity(0.22), interactive: true)
                }

                Spacer(minLength: 0)
            }
            .padding(.horizontal, 4)
        }
    }
}

// MARK: - Machine Strip

/// One glass chip per machine; tap to switch, long-press to edit or delete.
private struct MachineStrip: View {
    let hosts: [HostConfig]
    @Binding var selectedID: UUID?
    let stateFor: (HostConfig) -> HostConnectionState
    let onEdit: (HostConfig) -> Void
    let onDelete: (HostConfig) -> Void
    let onAdd: () -> Void

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            PulsarGlassGroup(spacing: 10) {
                HStack(spacing: 10) {
                    ForEach(hosts) { host in
                        chip(host)
                    }
                    Button {
                        PulsarHaptics.tap()
                        onAdd()
                    } label: {
                        Label("Pair", systemImage: "qrcode.viewfinder")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(PulsarPalette.accent)
                            .padding(.horizontal, 14)
                            .padding(.vertical, 16)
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
        let conn = stateFor(host)
        return Button {
            PulsarHaptics.selection()
            selectedID = host.id
        } label: {
            HStack(spacing: 8) {
                connectionDot(conn)
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 4) {
                        Text(host.label)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(selected ? PulsarPalette.star : PulsarPalette.muted)
                        if host.hostKey != nil {
                            Image(systemName: "checkmark.shield.fill")
                                .font(.caption2)
                                .foregroundStyle(PulsarPalette.green.opacity(0.85))
                        }
                    }
                    Text(host.isDemo ? "sample data" : "\(host.username)@\(host.hostname)")
                        .font(.pulsarMono(.caption2, size: 11))
                        .foregroundStyle(PulsarPalette.muted)
                        .lineLimit(1)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 9)
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .pulsarGlass(in: Capsule(), tint: selected ? PulsarPalette.accent.opacity(0.32) : nil, interactive: true)
        .overlay(
            Capsule().strokeBorder(selected ? PulsarPalette.accent.opacity(0.7) : .clear, lineWidth: 1)
        )
        .contextMenu {
            if !host.isDemo {
                Button("Edit machine", systemImage: "pencil") { onEdit(host) }
                Button("Remove machine", systemImage: "trash", role: .destructive) { onDelete(host) }
            }
        }
    }

    @ViewBuilder
    private func connectionDot(_ state: HostConnectionState) -> some View {
        switch state {
        case .connected:
            Circle().fill(PulsarPalette.green).frame(width: 7, height: 7)
        case .connecting:
            ProgressView().controlSize(.mini)
        case .failed:
            Circle().fill(PulsarPalette.red).frame(width: 7, height: 7)
        case .idle:
            Circle().fill(PulsarPalette.muted.opacity(0.5)).frame(width: 7, height: 7)
        }
    }
}

// MARK: - Global Inbox Row

private struct GlobalInboxRow: View {
    let waitingCount: Int
    let totalCount: Int

    var body: some View {
        HStack(spacing: 12) {
            ZStack {
                RoundedRectangle(cornerRadius: 11, style: .continuous)
                    .fill(PulsarPalette.violet.opacity(0.2))
                    .frame(width: 38, height: 38)
                Image(systemName: waitingCount > 0 ? "tray.full.fill" : "tray")
                    .font(.body.weight(.semibold))
                    .foregroundStyle(waitingCount > 0 ? PulsarPalette.accent : PulsarPalette.violet)
            }
            .frame(width: 43, height: 43)

            VStack(alignment: .leading, spacing: 2) {
                Text("Inbox")
                    .font(.pulsarDisplay(.body, size: 16).weight(.semibold))
                    .foregroundStyle(PulsarPalette.star)
                Text(
                    waitingCount > 0
                        ? (waitingCount == 1 ? "1 message waiting" : "\(waitingCount) messages waiting")
                        : (totalCount == 0 ? "No messages" : (totalCount == 1 ? "1 message" : "\(totalCount) messages"))
                )
                    .font(.caption)
                    .foregroundStyle(waitingCount > 0 ? PulsarPalette.accent : PulsarPalette.muted)
            }

            Spacer()

            if waitingCount > 0 {
                Text("\(waitingCount)")
                    .font(.pulsarMono(.caption2, size: 11).weight(.bold))
                    .foregroundStyle(PulsarPalette.accent)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .pulsarGlass(in: Capsule(), tint: PulsarPalette.accent.opacity(0.22))
            }
        }
        .padding(.vertical, 3)
    }
}

// MARK: - Session Row

private struct SessionRow: View {
    let session: PulsarSession

    var body: some View {
        HStack(spacing: 12) {
            SessionGlyph(seed: session.iconSeed, state: session.state, size: 38)

            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Text(session.displayTitle)
                        .font(.pulsarDisplay(.body, size: 16).weight(.semibold))
                        .foregroundStyle(session.state == .ended ? PulsarPalette.muted : PulsarPalette.star)
                        .lineLimit(1)

                    if session.state == .waiting {
                        Text(session.statusPhrase)
                            .font(.pulsarMono(.caption2, size: 10).weight(.semibold))
                            .foregroundStyle(PulsarPalette.accent)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(PulsarPalette.accent.opacity(0.16), in: Capsule())
                    }
                }

                HStack(spacing: 7) {
                    if let agent = session.agent {
                        Text(agent)
                            .font(.pulsarMono(.caption, size: 11))
                            .foregroundStyle(PulsarPalette.peri)
                    }
                    if session.isWorktree {
                        Image(systemName: "arrow.triangle.branch")
                            .font(.caption2)
                            .foregroundStyle(PulsarPalette.muted)
                            .accessibilityLabel("Git worktree")
                    }
                    if session.sandbox == "on" {
                        Image(systemName: "lock.shield")
                            .font(.caption2)
                            .foregroundStyle(PulsarPalette.muted)
                            .accessibilityLabel("Sandboxed")
                    }
                    if let pct = session.usage?.contextPercent {
                        ContextMeterBar(percent: pct)
                    }
                    if let date = session.lastActiveDate {
                        Text(date, style: .relative)
                            .font(.caption2)
                            .foregroundStyle(PulsarPalette.muted)
                            .lineLimit(1)
                    }
                }
            }

            Spacer(minLength: 4)

            HStack(spacing: 8) {
                if session.staged > 0 {
                    Text("\(session.staged)")
                        .font(.pulsarMono(.caption2, size: 11).weight(.bold))
                        .foregroundStyle(PulsarPalette.accent)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .pulsarGlass(in: Capsule(), tint: PulsarPalette.accent.opacity(0.2))
                        .accessibilityLabel(session.staged == 1 ? "1 message waiting" : "\(session.staged) messages waiting")
                }

                if session.state == .waiting {
                    Circle()
                        .fill(PulsarPalette.accent)
                        .frame(width: 8, height: 8)
                } else if session.state == .running {
                    Circle()
                        .fill(PulsarPalette.green)
                        .frame(width: 7, height: 7)
                }
            }
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
        .accessibilityValue(session.statusPhrase)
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
