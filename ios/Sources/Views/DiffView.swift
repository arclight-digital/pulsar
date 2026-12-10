import SwiftUI

struct DiffView: View {
    @EnvironmentObject private var appState: AppState
    let host: HostConfig
    let session: PulsarSession
    var onPasteIntoTerminal: ((String) -> Void)? = nil

    @State private var lastTurnOnly = false
    @State private var wrapLines = false
    @State private var collapsedFiles: Set<String> = []
    @State private var files: [DiffFile] = []
    @State private var isLoading = false
    @State private var errorText: String?
    @State private var commentTarget: CommentTarget?
    @State private var commentBody = ""

    private struct CommentTarget: Identifiable {
        let id = UUID()
        let path: String
        let line: Int
        let code: String
        let kind: DiffLine.Kind
    }

    private var totalAdditions: Int { files.reduce(0) { $0 + $1.additions } }
    private var totalDeletions: Int { files.reduce(0) { $0 + $1.deletions } }

    var body: some View {
        ScrollViewReader { proxy in
            VStack(spacing: 0) {
                headerBar(proxy: proxy)

                if isLoading {
                    ProgressView("Loading changes…")
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else if let errorText {
                    ContentUnavailableView(
                        "Could not load changes",
                        systemImage: "exclamationmark.triangle",
                        description: Text(errorText)
                    )
                } else if files.isEmpty {
                    ContentUnavailableView(
                        "No changes",
                        systemImage: "checkmark.circle",
                        description: Text(lastTurnOnly
                            ? "The agent's last turn changed no files."
                            : "The checkout matches how it was when the session started.")
                    )
                } else {
                    ScrollView {
                        LazyVStack(spacing: 12) {
                            ForEach(files) { file in
                                diffFileCard(file)
                                    .id(file.id)
                            }
                        }
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                    }
                }
            }
        }
        .task(id: lastTurnOnly) {
            await loadDiff()
        }
        .sheet(item: $commentTarget) { target in
            commentSheet(target)
        }
    }

    private func headerBar(proxy: ScrollViewProxy) -> some View {
        VStack(spacing: 8) {
            HStack(spacing: 8) {
                // Scope switcher
                Picker("Scope", selection: $lastTurnOnly) {
                    Text("All changes").tag(false)
                    Text("Last turn").tag(true)
                }
                .pickerStyle(.segmented)
                .frame(maxWidth: 210)

                Spacer()

                if files.count > 1 {
                    Menu {
                        ForEach(files) { file in
                            Button {
                                PulsarHaptics.selection()
                                collapsedFiles.remove(file.id)
                                withAnimation { proxy.scrollTo(file.id, anchor: .top) }
                            } label: {
                                Text("\(file.fileName) (+\(file.additions) -\(file.deletions))")
                            }
                        }
                    } label: {
                        Label("Jump to file", systemImage: "list.bullet")
                            .labelStyle(.iconOnly)
                    }
                    .pulsarGlassButton()
                }

                Button {
                    PulsarHaptics.selection()
                    wrapLines.toggle()
                } label: {
                    Label(wrapLines ? "Unwrap lines" : "Wrap lines", systemImage: wrapLines ? "arrow.left.and.right" : "text.word.spacing")
                        .labelStyle(.iconOnly)
                }
                .pulsarGlassButton(prominent: wrapLines)

                Button {
                    PulsarHaptics.tap()
                    Task { await loadDiff() }
                } label: {
                    Label("Reload changes", systemImage: "arrow.clockwise")
                        .labelStyle(.iconOnly)
                }
                .pulsarGlassButton()
            }

            if !files.isEmpty {
                HStack(spacing: 10) {
                    Text(files.count == 1 ? "1 file" : "\(files.count) files")
                        .font(.pulsarMono(.caption2, size: 11))
                        .foregroundStyle(PulsarPalette.muted)
                    Text("+\(totalAdditions)")
                        .font(.pulsarMono(.caption2, size: 11).weight(.semibold))
                        .foregroundStyle(PulsarPalette.green)
                    Text("-\(totalDeletions)")
                        .font(.pulsarMono(.caption2, size: 11).weight(.semibold))
                        .foregroundStyle(PulsarPalette.red)
                    Spacer()
                    Text("Tap a line to comment")
                        .font(.caption2)
                        .foregroundStyle(PulsarPalette.muted)
                }
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .pulsarGlass(in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .padding(.horizontal, 12)
        .padding(.bottom, 6)
    }

    private func diffFileCard(_ file: DiffFile) -> some View {
        let isCollapsed = collapsedFiles.contains(file.id)
        return VStack(spacing: 0) {
            Button {
                PulsarHaptics.selection()
                withAnimation(.snappy(duration: 0.2)) {
                    if isCollapsed {
                        collapsedFiles.remove(file.id)
                    } else {
                        collapsedFiles.insert(file.id)
                    }
                }
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: isCollapsed ? "chevron.right" : "chevron.down")
                        .font(.caption2.weight(.bold))
                        .foregroundStyle(PulsarPalette.muted)
                        .frame(width: 12)

                    VStack(alignment: .leading, spacing: 1) {
                        Text(file.fileName)
                            .font(.pulsarMono(.caption, size: 12).weight(.bold))
                            .foregroundStyle(PulsarPalette.star)
                            .lineLimit(1)
                        if !file.directoryPath.isEmpty {
                            Text(file.directoryPath)
                                .font(.pulsarMono(.caption2, size: 10))
                                .foregroundStyle(PulsarPalette.muted)
                                .lineLimit(1)
                                .truncationMode(.head)
                        }
                    }

                    Spacer()

                    HStack(spacing: 5) {
                        Text("+\(file.additions)")
                            .font(.pulsarMono(.caption2, size: 11).weight(.semibold))
                            .foregroundStyle(PulsarPalette.green)
                        Text("-\(file.deletions)")
                            .font(.pulsarMono(.caption2, size: 11).weight(.semibold))
                            .foregroundStyle(PulsarPalette.red)
                    }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
                .background(PulsarPalette.deep.opacity(0.65))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if !isCollapsed {
                if wrapLines {
                    diffHunksBody(file: file, fixedWidth: false)
                } else {
                    ScrollView(.horizontal, showsIndicators: true) {
                        diffHunksBody(file: file, fixedWidth: true)
                    }
                }
            }
        }
        .background(PulsarPalette.ink.opacity(0.92))
        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(PulsarPalette.muted.opacity(0.18), lineWidth: 1)
        )
    }

    private func diffHunksBody(file: DiffFile, fixedWidth: Bool) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(file.hunks) { hunk in
                Text(hunk.header)
                    .font(.pulsarMono(.caption2, size: 11))
                    .foregroundStyle(PulsarPalette.peri)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 5)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(PulsarPalette.deep.opacity(0.45))

                ForEach(hunk.lines) { line in
                    DiffLineRow(line: line, unwrap: fixedWidth)
                        .contentShape(Rectangle())
                        .onTapGesture {
                            if let num = line.newLine ?? line.oldLine {
                                PulsarHaptics.tap()
                                commentTarget = CommentTarget(
                                    path: file.path,
                                    line: num,
                                    code: line.text,
                                    kind: line.kind
                                )
                            }
                        }
                }
            }
        }
        .frame(minWidth: fixedWidth ? 360 : nil, alignment: .leading)
    }

    private func commentSheet(_ target: CommentTarget) -> some View {
        let canSend = !commentBody.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return NavigationStack {
            Form {
                Section("Referenced line") {
                    Text("\(target.path):\(target.line)")
                        .font(.pulsarMono(.caption, size: 12).weight(.semibold))
                        .foregroundStyle(PulsarPalette.peri)
                    Text(target.code.isEmpty ? " " : target.code)
                        .font(.pulsarMono(.caption, size: 12))
                        .foregroundStyle(target.kind == .added ? PulsarPalette.green : target.kind == .removed ? PulsarPalette.red : PulsarPalette.star)
                        .padding(8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(PulsarPalette.ink.opacity(0.85), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                }

                Section("Comment") {
                    TextField("Ask the agent to change or explain this line…", text: $commentBody, axis: .vertical)
                        .lineLimit(3...8)
                }

                if let onPasteIntoTerminal, session.state != .ended {
                    Section {
                        Button {
                            let lineText = "\(target.path):\(target.line): \(commentBody.trimmingCharacters(in: .whitespacesAndNewlines))"
                            onPasteIntoTerminal(lineText)
                            commentTarget = nil
                            commentBody = ""
                        } label: {
                            Label("Paste into agent prompt", systemImage: "terminal")
                                .font(.body.weight(.semibold))
                        }
                        .disabled(!canSend)
                    } footer: {
                        Text("Switches to Terminal and pastes path:line: comment directly into the prompt.")
                    }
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
                    Button("Send to Inbox") {
                        let lineText = "\(target.path):\(target.line): \(commentBody.trimmingCharacters(in: .whitespacesAndNewlines))"
                        Task {
                            try? await appState.transport(for: host).sendMessage(
                                to: session.name,
                                from: "ios",
                                text: lineText,
                                replyTo: nil
                            )
                            PulsarHaptics.success()
                            appState.showToast("Sent comment to Inbox")
                            await appState.refresh(silent: true)
                        }
                        commentTarget = nil
                        commentBody = ""
                    }
                    .disabled(!canSend)
                }
            }
        }
        .presentationDetents([.medium, .large])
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
    let unwrap: Bool

    var body: some View {
        HStack(alignment: .top, spacing: 6) {
            Text(line.newLine.map(String.init) ?? line.oldLine.map(String.init) ?? "")
                .font(.pulsarMono(.caption2, size: 10))
                .foregroundStyle(PulsarPalette.muted)
                .frame(width: 32, alignment: .trailing)

            Text(prefix + line.text)
                .font(.pulsarMono(.caption, size: 12))
                .foregroundStyle(textColor)
                .fixedSize(horizontal: unwrap, vertical: false)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 2.5)
        .background(bgColor)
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
        case .added: return PulsarPalette.green.opacity(0.11)
        case .removed: return PulsarPalette.red.opacity(0.11)
        case .context: return .clear
        }
    }
}
