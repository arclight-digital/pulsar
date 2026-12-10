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
                    "No messages",
                    systemImage: "tray",
                    description: Text("Messages to and from \(session.name) appear here.")
                )
            } else {
                ScrollView {
                    LazyVStack(spacing: 10) {
                        ForEach(sessionMessages) { msg in
                            VStack(alignment: .leading, spacing: 6) {
                                HStack(spacing: 6) {
                                    Text(msg.from.isEmpty ? "you" : msg.from)
                                        .font(.pulsarMono(.caption, size: 12).weight(.bold))
                                        .foregroundStyle(PulsarPalette.peri)
                                    Image(systemName: "arrow.right")
                                        .font(.caption2)
                                        .foregroundStyle(PulsarPalette.muted)
                                        .accessibilityLabel("to")
                                    Text(msg.to)
                                        .font(.pulsarMono(.caption, size: 12).weight(.bold))
                                        .foregroundStyle(PulsarPalette.peri)
                                    if !msg.read {
                                        Circle()
                                            .fill(PulsarPalette.accent)
                                            .frame(width: 7, height: 7)
                                            .accessibilityLabel("Unread")
                                    }
                                    Spacer()
                                    Text(msg.date, style: .relative)
                                        .font(.caption2)
                                        .foregroundStyle(PulsarPalette.muted)
                                }
                                Text(msg.text)
                                    .font(.subheadline)
                                    .foregroundStyle(PulsarPalette.star)
                                    .textSelection(.enabled)
                            }
                            .padding(14)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .pulsarGlass(in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                        }
                    }
                    .padding()
                }
            }

            PulsarGlassGroup(spacing: 8) {
                HStack(alignment: .bottom, spacing: 8) {
                    TextField("Message \(session.name)", text: $draft, axis: .vertical)
                        .lineLimit(1...4)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 11)
                        .pulsarGlass(in: RoundedRectangle(cornerRadius: 22, style: .continuous))

                    Button {
                        Task { await send() }
                    } label: {
                        Label("Send", systemImage: "arrow.up")
                            .labelStyle(.iconOnly)
                            .font(.body.weight(.bold))
                            .frame(width: 30, height: 30)
                    }
                    .pulsarGlassButton(prominent: true)
                    .buttonBorderShape(.circle)
                    .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || isSending)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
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
