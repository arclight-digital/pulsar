import SwiftUI

struct DiffView: View {
    @EnvironmentObject private var appState: AppState
    let host: HostConfig
    let session: PulsarSession

    @State private var lastTurnOnly = false
    @State private var files: [DiffFile] = []
    @State private var isLoading = false
    @State private var errorText: String?
    @State private var commentTarget: CommentTarget?
    @State private var commentBody = ""

    private struct CommentTarget: Identifiable {
        let id = UUID()
        let path: String
        let line: Int
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Toggle("Last turn only", isOn: $lastTurnOnly)
                    .toggleStyle(.switch)
                Spacer()
                Button {
                    Task { await loadDiff() }
                } label: {
                    Label("Reload diff", systemImage: "arrow.clockwise")
                        .labelStyle(.iconOnly)
                }
                .pulsarGlassButton()
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            .pulsarGlass(in: RoundedRectangle(cornerRadius: 18, style: .continuous))
            .padding(.horizontal)
            .padding(.bottom, 8)

            if isLoading {
                ProgressView("Loading diff")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if let errorText {
                ContentUnavailableView("Could not load the diff", systemImage: "exclamationmark.triangle", description: Text(errorText))
            } else if files.isEmpty {
                ContentUnavailableView("No changes", systemImage: "checkmark.circle", description: Text(lastTurnOnly ? "The agent's last turn changed no files." : "The checkout matches how it was when the session started."))
            } else {
                List {
                    ForEach(files) { file in
                        Section {
                            ForEach(file.hunks) { hunk in
                                Text(hunk.header)
                                    .font(.pulsarMono(.caption2, size: 11))
                                    .foregroundStyle(PulsarPalette.peri)
                                    .listRowBackground(PulsarPalette.deep.opacity(0.6))

                                ForEach(hunk.lines) { line in
                                    DiffLineRow(line: line)
                                        .contentShape(Rectangle())
                                        .onTapGesture {
                                            if let num = line.newLine ?? line.oldLine {
                                                commentTarget = CommentTarget(path: file.path, line: num)
                                            }
                                        }
                                }
                            }
                        } header: {
                            HStack {
                                Text(file.path)
                                    .font(.pulsarMono(.caption, size: 12).weight(.bold))
                                    .foregroundStyle(PulsarPalette.star)
                                    .textCase(nil)
                                Spacer()
                                Text("+\(file.additions)")
                                    .font(.pulsarMono(.caption2, size: 11))
                                    .foregroundStyle(PulsarPalette.green)
                                Text("-\(file.deletions)")
                                    .font(.pulsarMono(.caption2, size: 11))
                                    .foregroundStyle(PulsarPalette.red)
                            }
                        }
                    }
                }
                .listStyle(.plain)
                .scrollContentBackground(.hidden)
                .background(PulsarPalette.ink.opacity(0.85))
            }
        }
        .task(id: lastTurnOnly) {
            await loadDiff()
        }
        .sheet(item: $commentTarget) { target in
            NavigationStack {
                Form {
                    Section("Line") {
                        Text("\(target.path):\(target.line)")
                            .font(.pulsarMono(.footnote, size: 13))
                    }
                    Section("Comment") {
                        TextField("Sent as path:line: comment", text: $commentBody, axis: .vertical)
                            .lineLimit(3...8)
                    }
                }
                .pulsarListGround()
                .navigationTitle("Comment on line")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Cancel") {
                            commentTarget = nil
                            commentBody = ""
                        }
                    }
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Send") {
                            let lineText = "\(target.path):\(target.line): \(commentBody)"
                            Task {
                                try? await appState.transport(for: host).sendMessage(
                                    to: session.name,
                                    from: "ios",
                                    text: lineText,
                                    replyTo: nil
                                )
                                await appState.refresh()
                            }
                            commentTarget = nil
                            commentBody = ""
                        }
                        .disabled(commentBody.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                }
            }
            .presentationDetents([.medium])
        }
    }

    private func loadDiff() async {
        isLoading = true
        errorText = nil
        defer { isLoading = false }
        do {
            let raw = try await appState.transport(for: host).fetchDiff(
                session: session.name,
                lastTurnOnly: lastTurnOnly
            )
            files = UnifiedDiffParser.parse(raw)
        } catch {
            errorText = error.localizedDescription
        }
    }
}

private struct DiffLineRow: View {
    let line: DiffLine

    var body: some View {
        HStack(alignment: .top, spacing: 6) {
            Text(line.newLine.map(String.init) ?? line.oldLine.map(String.init) ?? "")
                .font(.pulsarMono(.caption2, size: 11))
                .foregroundStyle(PulsarPalette.muted)
                .frame(width: 34, alignment: .trailing)

            Text(prefix + line.text)
                .font(.pulsarMono(.caption, size: 12))
                .foregroundStyle(textColor)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .listRowBackground(bgColor)
        .listRowInsets(EdgeInsets(top: 2, leading: 8, bottom: 2, trailing: 8))
    }

    private var prefix: String {
        switch line.kind {
        case .added: return "+"
        case .removed: return "-"
        case .context: return " "
        }
    }

    private var textColor: Color {
        switch line.kind {
        case .added: return PulsarPalette.green
        case .removed: return PulsarPalette.red
        case .context: return PulsarPalette.star
        }
    }

    private var bgColor: Color {
        switch line.kind {
        case .added: return PulsarPalette.green.opacity(0.12)
        case .removed: return PulsarPalette.red.opacity(0.12)
        case .context: return .clear
        }
    }
}
