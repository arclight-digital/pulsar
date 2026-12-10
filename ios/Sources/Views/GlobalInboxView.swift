import SwiftUI

/// Unified Inbox across every session on the selected Pulsar machine,
/// mirroring desktop Pulsar Agents 26.12.1 (Waiting grouped by recipient, plus All).
struct GlobalInboxView: View {
    enum Filter: String, CaseIterable, Identifiable {
        case waiting = "Waiting"
        case all = "All"
        var id: String { rawValue }
    }

    @EnvironmentObject private var appState: AppState
    let host: HostConfig

    @State private var filter: Filter = .waiting

    private var waitingMessages: [PulsarMessage] {
        appState.messages.filter(\.isWaiting)
    }

    var body: some View {
        VStack(spacing: 0) {
            Picker("Filter", selection: $filter) {
                Text(waitingMessages.isEmpty ? "Waiting" : "Waiting (\(waitingMessages.count))")
                    .tag(Filter.waiting)
                Text("All (\(appState.messages.count))")
                    .tag(Filter.all)
            }
            .pickerStyle(.segmented)
            .padding(.horizontal, 14)
            .padding(.vertical, 8)

            switch filter {
            case .waiting:
                waitingList
            case .all:
                allList
            }
        }
        .background(PulsarBackdrop())
        .navigationTitle("Inbox")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button {
                    PulsarHaptics.tap()
                    Task { await appState.refresh() }
                } label: {
                    Label("Refresh inbox", systemImage: "arrow.clockwise")
                }
            }
        }
    }

    @ViewBuilder
    private var waitingList: some View {
        if waitingMessages.isEmpty {
            ContentUnavailableView(
                "Nothing waiting",
                systemImage: "tray",
                description: Text("Messages from other sessions wait here until you paste them into an agent's prompt or mark them read.")
            )
        } else {
            let grouped = Dictionary(grouping: waitingMessages, by: \.to)
            ScrollView {
                LazyVStack(spacing: 14) {
                    ForEach(grouped.keys.sorted(), id: \.self) { sessionName in
                        let items = (grouped[sessionName] ?? []).sorted { $0.at < $1.at }
                        let session = appState.sessions.first { $0.name == sessionName }
                        VStack(alignment: .leading, spacing: 10) {
                            HStack(spacing: 10) {
                                SessionGlyph(
                                    seed: session?.iconSeed ?? sessionName,
                                    state: session?.state ?? .running,
                                    size: 30
                                )
                                Button {
                                    PulsarHaptics.selection()
                                    appState.destination = .session(sessionName)
                                } label: {
                                    VStack(alignment: .leading, spacing: 1) {
                                        Text(session?.displayTitle ?? sessionName)
                                            .font(.pulsarDisplay(.subheadline, size: 15).weight(.semibold))
                                            .foregroundStyle(PulsarPalette.star)
                                        Text(items.count == 1 ? "1 message waiting" : "\(items.count) messages waiting")
                                            .font(.caption2)
                                            .foregroundStyle(PulsarPalette.accent)
                                    }
                                }
                                .buttonStyle(.plain)

                                Spacer()

                                Button("Mark read") {
                                    Task { await appState.markMessagesRead(items.map(\.id), read: true) }
                                }
                                .font(.caption.weight(.semibold))
                                .pulsarGlassButton()
                            }

                            ForEach(items) { msg in
                                InboxMessageCard(
                                    message: msg,
                                    showRecipient: false,
                                    onPaste: {
                                        Task { await appState.takeAndPasteMessage(msg) }
                                    },
                                    onToggleRead: {
                                        Task { await appState.markMessagesRead([msg.id], read: !msg.read) }
                                    },
                                    onDelete: {
                                        Task { await appState.deleteMessages([msg.id]) }
                                    }
                                )
                            }
                        }
                        .padding(14)
                        .pulsarGlass(in: RoundedRectangle(cornerRadius: 20, style: .continuous))
                    }
                }
                .padding()
            }
            .refreshable {
                await appState.refresh()
            }
        }
    }

    @ViewBuilder
    private var allList: some View {
        if appState.messages.isEmpty {
            ContentUnavailableView(
                "No messages",
                systemImage: "tray",
                description: Text("Messages between sessions on \(host.label) appear here.")
            )
        } else {
            ScrollView {
                LazyVStack(spacing: 10) {
                    ForEach(appState.messages) { msg in
                        InboxMessageCard(
                            message: msg,
                            showRecipient: true,
                            onPaste: msg.isWaiting ? {
                                Task { await appState.takeAndPasteMessage(msg) }
                            } : nil,
                            onToggleRead: {
                                Task { await appState.markMessagesRead([msg.id], read: !msg.read) }
                            },
                            onDelete: {
                                Task { await appState.deleteMessages([msg.id]) }
                            }
                        )
                    }
                }
                .padding()
            }
            .refreshable {
                await appState.refresh()
            }
        }
    }
}
