import SwiftUI

struct SessionDetailView: View {
    enum Tab: String, CaseIterable, Identifiable {
        case terminal = "Terminal"
        case diff = "Changes"
        case inbox = "Inbox"
        var id: String { rawValue }
    }

    @EnvironmentObject private var appState: AppState
    let host: HostConfig
    let session: PulsarSession

    @State private var selectedTab: Tab = .terminal
    @State private var reconnectToken = UUID()
    @State private var resumedEndedSession = false
    @State private var showingRename = false
    @State private var renameDraft = ""

    private var unreadForSession: Int {
        appState.messages.filter { $0.to == session.name && $0.isWaiting }.count
    }

    var body: some View {
        VStack(spacing: 0) {
            tabBar

            switch selectedTab {
            case .terminal:
                if session.state == .ended && !resumedEndedSession {
                    StoppedSessionView(
                        session: session,
                        waitingMessages: unreadForSession,
                        onContinue: {
                            PulsarHaptics.tap()
                            resumedEndedSession = true
                        },
                        onArchive: {
                            Task { await appState.archiveSession(session) }
                        }
                    )
                } else {
                    TerminalContainerView(
                        host: host,
                        session: session,
                        transport: appState.transport(for: host),
                        unreadMessages: unreadForSession,
                        onOpenChanges: { selectedTab = .diff },
                        onOpenInbox: { selectedTab = .inbox }
                    )
                    .id(reconnectToken)
                }
            case .diff:
                DiffView(host: host, session: session, onPasteIntoTerminal: { text in
                    appState.queueTerminalPaste(session: session.name, text: text)
                    resumedEndedSession = true
                    selectedTab = .terminal
                })
            case .inbox:
                InboxView(host: host, session: session, onJumpToTerminal: {
                    resumedEndedSession = true
                    selectedTab = .terminal
                })
            }
        }
        .background(PulsarBackdrop())
        .navigationTitle(session.displayTitle)
        .navigationBarTitleDisplayMode(.inline)
        .onChange(of: appState.pendingTerminalText[session.name]) { _, newText in
            if newText != nil {
                resumedEndedSession = true
                selectedTab = .terminal
            }
        }
        .alert("Rename session", isPresented: $showingRename) {
            TextField("Title", text: $renameDraft)
            Button("Cancel", role: .cancel) {}
            Button("Save") {
                let title = renameDraft.trimmingCharacters(in: .whitespacesAndNewlines)
                Task { await appState.renameSession(session, title: title) }
            }
        } message: {
            Text("Shown in the sidebar for \(session.name).")
        }
        .toolbar {
            ToolbarItem(placement: .principal) {
                HStack(spacing: 9) {
                    SessionGlyph(seed: session.iconSeed, state: session.state, size: 28)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(session.displayTitle)
                            .font(.pulsarDisplay(.headline, size: 15).weight(.semibold))
                            .foregroundStyle(PulsarPalette.star)
                            .lineLimit(1)
                        Text(subtitleText)
                            .font(.pulsarMono(.caption2, size: 11))
                            .foregroundStyle(PulsarPalette.muted)
                            .lineLimit(1)
                    }
                }
                .accessibilityElement(children: .combine)
            }

            ToolbarItemGroup(placement: .primaryAction) {
                Menu {
                    if selectedTab == .terminal && (session.state != .ended || resumedEndedSession) {
                        Button {
                            PulsarHaptics.tap()
                            reconnectToken = UUID()
                        } label: {
                            Label("Reconnect terminal", systemImage: "arrow.clockwise")
                        }
                    }

                    Button {
                        renameDraft = session.title ?? session.name
                        showingRename = true
                    } label: {
                        Label("Rename session", systemImage: "pencil")
                    }

                    if session.state != .ended {
                        Button(role: .destructive) {
                            Task { await appState.stopSession(session) }
                        } label: {
                            Label("Stop session", systemImage: "stop.circle")
                        }
                    }

                    Divider()

                    if session.isArchived {
                        Button {
                            Task { await appState.unarchiveSession(session) }
                        } label: {
                            Label("Restore", systemImage: "tray.and.arrow.up")
                        }
                    } else {
                        Button {
                            Task { await appState.archiveSession(session) }
                        } label: {
                            Label("Archive session", systemImage: "archivebox")
                        }
                    }
                } label: {
                    Label("Session actions", systemImage: "ellipsis.circle")
                }
            }
        }
    }

    private var subtitleText: String {
        var parts = [host.label]
        if session.projectName != "Other" { parts.append(session.projectName) }
        return parts.joined(separator: " · ")
    }

    private var tabBar: some View {
        PulsarGlassGroup(spacing: 6) {
            HStack(spacing: 6) {
                ForEach(Tab.allCases) { tab in
                    let isSelected = selectedTab == tab
                    Button {
                        PulsarHaptics.selection()
                        withAnimation(.snappy(duration: 0.2)) {
                            selectedTab = tab
                        }
                    } label: {
                        HStack(spacing: 5) {
                            Text(tab.rawValue)
                                .font(.subheadline.weight(isSelected ? .semibold : .medium))
                            if tab == .inbox && unreadForSession > 0 {
                                Text("\(unreadForSession)")
                                    .font(.pulsarMono(.caption2, size: 10).weight(.bold))
                                    .padding(.horizontal, 5)
                                    .padding(.vertical, 1)
                                    .background(PulsarPalette.accent.opacity(0.22), in: Capsule())
                                    .foregroundStyle(PulsarPalette.accent)
                            } else if tab == .diff && session.snapshots > 0 {
                                Text("\(session.snapshots)")
                                    .font(.pulsarMono(.caption2, size: 10))
                                    .foregroundStyle(PulsarPalette.muted)
                            }
                        }
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 8)
                        .foregroundStyle(isSelected ? PulsarPalette.star : PulsarPalette.muted)
                        .background(
                            isSelected ? PulsarPalette.accent.opacity(0.22) : Color.clear,
                            in: Capsule()
                        )
                        .overlay(
                            Capsule().strokeBorder(isSelected ? PulsarPalette.accent.opacity(0.5) : .clear, lineWidth: 1)
                        )
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(4)
            .pulsarGlass(in: Capsule())
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
    }
}

// MARK: - Stopped Session Card (matches desktop 26.12.1)

private struct StoppedSessionView: View {
    let session: PulsarSession
    let waitingMessages: Int
    let onContinue: () -> Void
    let onArchive: () -> Void

    var body: some View {
        ScrollView {
            VStack(spacing: 20) {
                SessionGlyph(seed: session.iconSeed, state: .ended, size: 64)
                    .padding(.top, 20)

                VStack(spacing: 6) {
                    Text(session.displayTitle)
                        .font(.pulsarDisplay(.title2, size: 22).weight(.semibold))
                        .foregroundStyle(PulsarPalette.star)
                        .multilineTextAlignment(.center)

                    if let stopped = session.lastActiveDate {
                        Text("Stopped \(stopped, style: .relative) ago")
                            .font(.subheadline)
                            .foregroundStyle(PulsarPalette.muted)
                    } else {
                        Text("Session stopped")
                            .font(.subheadline)
                            .foregroundStyle(PulsarPalette.muted)
                    }
                }

                VStack(alignment: .leading, spacing: 10) {
                    if let agent = session.agent {
                        metaRow("Agent", value: agent, mono: true)
                    }
                    if let dir = session.dir {
                        metaRow("Folder", value: dir, mono: true)
                    }
                    metaRow(
                        "Snapshots",
                        value: session.snapshots == 0 ? "None" : (session.snapshots == 1 ? "1 saved" : "\(session.snapshots) saved"),
                        mono: false
                    )
                    if waitingMessages > 0 {
                        metaRow("Waiting", value: waitingMessages == 1 ? "1 message in Inbox" : "\(waitingMessages) messages in Inbox", mono: false)
                    }
                }
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .pulsarGlass(in: RoundedRectangle(cornerRadius: 20, style: .continuous))

                VStack(spacing: 10) {
                    Button(action: onContinue) {
                        Label("Continue session", systemImage: "play.fill")
                            .font(.body.weight(.semibold))
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 6)
                    }
                    .pulsarGlassButton(prominent: true)

                    if !session.isArchived {
                        Button(action: onArchive) {
                            Label("Archive", systemImage: "archivebox")
                                .font(.subheadline.weight(.medium))
                                .frame(maxWidth: .infinity)
                                .padding(.vertical, 4)
                        }
                        .pulsarGlassButton()
                    }
                }
            }
            .padding(.horizontal, 24)
            .padding(.bottom, 32)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func metaRow(_ label: String, value: String, mono: Bool) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(label)
                .font(.caption.weight(.medium))
                .foregroundStyle(PulsarPalette.muted)
                .frame(width: 78, alignment: .leading)
            Text(value)
                .font(mono ? .pulsarMono(.caption, size: 12) : .subheadline)
                .foregroundStyle(PulsarPalette.star)
                .lineLimit(2)
                .textSelection(.enabled)
        }
    }
}
