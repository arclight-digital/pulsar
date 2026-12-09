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

            Divider()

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
        .navigationTitle(session.displayTitle)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                if selectedTab == .terminal {
                    Button {
                        reconnectToken = UUID()
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                    .help("Reconnect Terminal")
                }

                if session.state != .ended {
                    Button(role: .destructive) {
                        Task {
                            try? await appState.transport(for: host).stopSession(name: session.name)
                            await appState.refresh()
                        }
                    } label: {
                        Image(systemName: "stop.circle")
                    }
                    .help("Stop Session")
                }
            }
        }
    }
}
