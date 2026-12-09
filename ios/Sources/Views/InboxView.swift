import SwiftUI

struct InboxView: View {
    @EnvironmentObject private var appState: AppState
    let host: HostConfig
    let session: PulsarSession

    @State private var draft = ""
    @State private var isSending = false

    private var sessionMessages: [PulsarMessage] {
        appState.messages
            .filter { $0.to == session.name || $0.from == session.name }
            .sorted { $0.at > $1.at }
    }

    var body: some View {
        VStack(spacing: 0) {
            if sessionMessages.isEmpty {
                ContentUnavailableView(
                    "Inbox Empty",
                    systemImage: "tray",
                    description: Text("Messages to and from \(session.name) appear here.")
                )
            } else {
                List(sessionMessages) { msg in
                    VStack(alignment: .leading, spacing: 4) {
                        HStack {
                            Text("\(msg.from) → \(msg.to)")
                                .font(.caption.bold().monospaced())
                            if !msg.read {
                                Circle()
                                    .fill(.blue)
                                    .frame(width: 7, height: 7)
                            }
                            Spacer()
                            Text(msg.date, style: .relative)
                                .font(.caption2)
                                .foregroundStyle(.tertiary)
                        }
                        Text(msg.text)
                            .font(.subheadline)
                            .textSelection(.enabled)
                    }
                    .padding(.vertical, 2)
                }
                .listStyle(.plain)
            }

            Divider()

            HStack(spacing: 8) {
                TextField("Send message to \(session.name)...", text: $draft, axis: .vertical)
                    .textFieldStyle(.roundedBorder)
                    .lineLimit(1...4)

                Button {
                    Task { await send() }
                } label: {
                    Image(systemName: "paperplane.fill")
                }
                .buttonStyle(.borderedProminent)
                .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || isSending)
            }
            .padding(10)
            .background(.bar)
        }
    }

    private func send() async {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        isSending = true
        defer { isSending = false }
        do {
            try await appState.transport(for: host).sendMessage(
                to: session.name,
                from: "ios",
                text: text,
                replyTo: nil
            )
            draft = ""
            await appState.refresh()
        } catch {
            appState.errorMessage = error.localizedDescription
        }
    }
}
