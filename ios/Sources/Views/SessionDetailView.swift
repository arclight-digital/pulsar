import SwiftUI

struct SessionDetailView: View {
    enum Tab: String, CaseIterable, Identifiable {
        case terminal = "Terminal"
        case diff = "Diff"
        case inbox = "Inbox"
        var id: String { rawValue }
    }

    @EnvironmentObject private var appState: AppState
    let host: HostConfig
    let session: PulsarSession

    @State private var selectedTab: Tab = .terminal
    @State private var reconnectToken = UUID()

    var body: some View {
        VStack(spacing: 0) {
            Picker("View", selection: $selectedTab) {
                ForEach(Tab.allCases) { tab in
                    Text(tab.rawValue).tag(tab)
                }
            }
            .pickerStyle(.segmented)
            .padding(.horizontal)
            .padding(.vertical, 8)

            switch selectedTab {
            case .terminal:
                TerminalContainerView(
                    transport: appState.transport(for: host),
                    sessionName: session.name
                )
                .id(reconnectToken)
            case .diff:
                DiffView(host: host, session: session)
            case .inbox:
                InboxView(host: host, session: session)
            }
        }
        .background(PulsarBackdrop())
        .navigationTitle(session.displayTitle)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .principal) {
                HStack(spacing: 8) {
                    StatusOrb(state: session.state)
                    VStack(spacing: 0) {
                        Text(session.displayTitle)
                            .font(.headline)
                            .lineLimit(1)
                        Text(session.agent.map { "\($0) · \(session.state.label)" } ?? session.state.label)
                            .font(.pulsarMono(.caption2, size: 11))
                            .foregroundStyle(PulsarPalette.muted)
                    }
                }
                .accessibilityElement(children: .combine)
            }
            ToolbarItemGroup(placement: .primaryAction) {
                if selectedTab == .terminal {
                    Button {
                        reconnectToken = UUID()
                    } label: {
                        Label("Reconnect terminal", systemImage: "arrow.clockwise")
                    }
                }

                if session.state != .ended {
                    Button(role: .destructive) {
                        Task {
                            try? await appState.transport(for: host).stopSession(name: session.name)
                            await appState.refresh()
                        }
                    } label: {
                        Label("Stop session", systemImage: "stop.circle")
                    }
                    .tint(PulsarPalette.red)
                }
            }
        }
    }
}
