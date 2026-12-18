import SwiftUI

struct InboxView: View {
    @EnvironmentObject private var appState: AppState
    let host: HostConfig
    let session: PulsarSession
    var onJumpToTerminal: (() -> Void)? = nil

    @State private var draft = ""
    @State private var replyingTo: PulsarMessage?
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
                    description: Text("Messages to and from \(session.displayTitle) appear here.")
                )
            } else {
                ScrollView {
                    LazyVStack(spacing: 10) {
                        ForEach(sessionMessages) { msg in
                            InboxMessageCard(
                                message: msg,
                                showRecipient: true,
                                onPaste: (msg.to == session.name && msg.isWaiting) ? {
                                    Task {
                                        await appState.takeAndPasteMessage(msg)
                                        onJumpToTerminal?()
                                    }
                                } : nil,
                                onReply: {
                                    PulsarHaptics.selection()
                                    replyingTo = msg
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
                    .padding()
                }
                .refreshable {
                    await appState.refresh()
                }
            }

            composer
        }
    }

    private var composer: some View {
        VStack(spacing: 6) {
            if let reply = replyingTo {
                HStack(spacing: 8) {
                    Image(systemName: "arrowshape.turn.up.left.fill")
                        .font(.caption2)
                        .foregroundStyle(PulsarPalette.accent)
                    Text("Replying to \(reply.senderLabel)")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(PulsarPalette.star)
                    Spacer()
                    Button {
                        replyingTo = nil
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                            .foregroundStyle(PulsarPalette.muted)
                    }
                    .buttonStyle(.plain)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 6)
                .pulsarGlass(in: Capsule())
                .padding(.horizontal, 12)
            }

            PulsarGlassGroup(spacing: 8) {
                HStack(alignment: .bottom, spacing: 8) {
                    TextField("Message \(session.displayTitle)", text: $draft, axis: .vertical)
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
                replyTo: replyingTo?.id
            )
            draft = ""
            replyingTo = nil
            PulsarHaptics.success()
            await appState.refresh(silent: true)
        } catch {
            appState.errorMessage = error.localizedDescription
        }
    }
}

// MARK: - Shared Inbox Message Card

struct InboxMessageCard: View {
    let message: PulsarMessage
    var showRecipient: Bool = true
    var onPaste: (() -> Void)? = nil
    var onReply: (() -> Void)? = nil
    var onToggleRead: (() -> Void)? = nil
    var onDelete: (() -> Void)? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Text(message.senderLabel)
                    .font(.pulsarMono(.caption, size: 12).weight(.bold))
                    .foregroundStyle(PulsarPalette.peri)

                if showRecipient {
                    Image(systemName: "arrow.right")
                        .font(.caption2)
                        .foregroundStyle(PulsarPalette.muted)
                        .accessibilityLabel("to")
                    Text(message.to)
                        .font(.pulsarMono(.caption, size: 12).weight(.bold))
                        .foregroundStyle(PulsarPalette.peri)
                }

                if !message.read {
                    Circle()
                        .fill(PulsarPalette.accent)
                        .frame(width: 7, height: 7)
                        .accessibilityLabel("Unread")
                }

                Spacer()

                Text(message.date, style: .relative)
                    .font(.caption2)
                    .foregroundStyle(PulsarPalette.muted)
            }

            if let re = message.re, !re.isEmpty {
                Text("re: \(re)")
                    .font(.pulsarMono(.caption2, size: 10))
                    .foregroundStyle(PulsarPalette.muted)
            }

            Text(message.text)
                .font(.subheadline)
                .foregroundStyle(PulsarPalette.star)
                .textSelection(.enabled)

            HStack(spacing: 8) {
                if let onPaste {
                    Button(action: onPaste) {
                        Label("Paste into prompt", systemImage: "terminal")
                            .font(.caption.weight(.semibold))
                    }
                    .pulsarGlassButton(prominent: true)
                }

                if let onReply {
                    Button(action: onReply) {
                        Label("Reply", systemImage: "arrowshape.turn.up.left")
                            .font(.caption.weight(.medium))
                    }
                    .pulsarGlassButton()
                }

                Spacer()

                Menu {
                    Button {
                        UIPasteboard.general.string = message.text
                        PulsarHaptics.tap()
                    } label: {
                        Label("Copy text", systemImage: "doc.on.doc")
                    }

                    if let onToggleRead {
                        Button(action: onToggleRead) {
                            Label(message.read ? "Mark unread" : "Mark read", systemImage: message.read ? "envelope.badge" : "envelope.open")
                        }
                    }

                    if let onDelete {
                        Divider()
                        Button(role: .destructive, action: onDelete) {
                            Label("Delete", systemImage: "trash")
                        }
                    }
                } label: {
                    Image(systemName: "ellipsis")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(PulsarPalette.muted)
                        .padding(6)
                }
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .fill(PulsarPalette.card.opacity(message.read ? 0.45 : 0.72))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(message.read ? PulsarPalette.muted.opacity(0.14) : PulsarPalette.accent.opacity(0.4), lineWidth: 1)
        )
    }
}
