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
                    Image(systemName: "arrow.clockwise")
                }
            }
            .padding(.horizontal)
            .padding(.vertical, 8)

            Divider()

            if isLoading {
                ProgressView("Loading diff...")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if let errorText {
                ContentUnavailableView("Could Not Load Diff", systemImage: "exclamationmark.triangle", description: Text(errorText))
            } else if files.isEmpty {
                ContentUnavailableView("No Changes", systemImage: "checkmark.circle", description: Text("Working tree matches the snapshot."))
            } else {
                List {
                    ForEach(files) { file in
                        Section {
                            ForEach(file.hunks) { hunk in
                                Text(hunk.header)
                                    .font(.caption2.monospaced())
                                    .foregroundStyle(.secondary)
                                    .listRowBackground(Color.secondary.opacity(0.08))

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
                                    .font(.caption.monospaced().bold())
                                    .textCase(nil)
                                Spacer()
                                Text("+\(file.additions) -\(file.deletions)")
                                    .font(.caption2.monospaced())
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
                }
                .listStyle(.plain)
            }
        }
        .task(id: lastTurnOnly) {
            await loadDiff()
        }
        .sheet(item: $commentTarget) { target in
            NavigationStack {
                Form {
                    Section("Target") {
                        Text("\(target.path):\(target.line)")
                            .font(.footnote.monospaced())
                    }
                    Section("Review Comment") {
                        TextField("Sent as path:line: comment", text: $commentBody, axis: .vertical)
                            .lineLimit(3...8)
                    }
                }
                .navigationTitle("Comment on Diff")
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
                .font(.caption2.monospaced())
                .foregroundStyle(.tertiary)
                .frame(width: 34, alignment: .trailing)

            Text(prefix + line.text)
                .font(.caption.monospaced())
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
        case .added: return .green
        case .removed: return .red
        case .context: return .primary
        }
    }

    private var bgColor: Color {
        switch line.kind {
        case .added: return .green.opacity(0.08)
        case .removed: return .red.opacity(0.08)
        case .context: return .clear
        }
    }
}
