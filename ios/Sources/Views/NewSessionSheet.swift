import SwiftUI

struct NewSessionSheet: View {
    @Environment(\.dismiss) private var dismiss
    @EnvironmentObject private var appState: AppState
    let host: HostConfig

    @State private var agent = "claude"
    @State private var name = ""
    @State private var directory = "~/projects"
    @State private var worktree = false
    @State private var sandbox = false
    @State private var isStarting = false
    @State private var errorText: String?

    private let agents = ["claude", "agy", "codex", "opencode"]

    private var cleanName: String {
        name.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    var body: some View {
        NavigationStack {
            Form {
                // Live deterministic avatar preview matching what desktop & iOS will draw
                Section {
                    HStack(spacing: 14) {
                        SessionGlyph(
                            seed: cleanName.isEmpty ? agent : cleanName,
                            state: .running,
                            size: 46
                        )
                        VStack(alignment: .leading, spacing: 3) {
                            Text(cleanName.isEmpty ? "New session" : cleanName)
                                .font(.pulsarDisplay(.headline, size: 17).weight(.semibold))
                                .foregroundStyle(PulsarPalette.star)
                            Text("\(agent) on \(host.label)")
                                .font(.pulsarMono(.caption, size: 12))
                                .foregroundStyle(PulsarPalette.peri)
                        }
                    }
                    .padding(.vertical, 4)
                }

                Section("Agent") {
                    Picker("Agent", selection: $agent) {
                        ForEach(agents, id: \.self) { a in
                            Text(a).tag(a)
                        }
                    }
                    .pickerStyle(.segmented)
                }

                Section("Session") {
                    TextField("Session name, such as fix-auth", text: $name)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    TextField("Project directory", text: $directory)
                        .font(.pulsarMono(.body, size: 14))
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()

                    if !appState.recentDirectories.isEmpty {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 8) {
                                ForEach(appState.recentDirectories, id: \.self) { dir in
                                    let isSelected = directory == dir
                                    Button {
                                        PulsarHaptics.selection()
                                        directory = dir
                                    } label: {
                                        Text(URL(fileURLWithPath: dir).lastPathComponent)
                                            .font(.pulsarMono(.caption, size: 12).weight(isSelected ? .semibold : .regular))
                                            .foregroundStyle(isSelected ? PulsarPalette.accent : PulsarPalette.star)
                                            .padding(.horizontal, 10)
                                            .padding(.vertical, 6)
                                            .background(
                                                isSelected ? PulsarPalette.accent.opacity(0.2) : PulsarPalette.deep.opacity(0.5),
                                                in: Capsule()
                                            )
                                    }
                                    .buttonStyle(.plain)
                                }
                            }
                            .padding(.vertical, 2)
                        }
                    }
                }

                Section("Isolation") {
                    Toggle("Own git worktree", isOn: $worktree)
                    Toggle("Sandboxed", isOn: $sandbox)
                }

                if let errorText {
                    Section {
                        Text(errorText)
                            .foregroundStyle(PulsarPalette.red)
                            .font(.footnote)
                    }
                }
            }
            .pulsarListGround()
            .navigationTitle("New session")
            .navigationBarTitleDisplayMode(.inline)
            .onAppear {
                if let recent = appState.recentDirectories.first {
                    directory = recent
                }
            }
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Start") {
                        Task { await start() }
                    }
                    .disabled(cleanName.isEmpty || isStarting)
                }
            }
        }
    }

    private func start() async {
        isStarting = true
        errorText = nil
        defer { isStarting = false }
        let targetName = cleanName
        do {
            try await appState.transport(for: host).startSession(
                agent: agent,
                name: targetName,
                directory: directory,
                worktree: worktree,
                sandbox: sandbox
            )
            PulsarHaptics.success()
            await appState.refresh(silent: true)
            appState.destination = .session(targetName)
            appState.showToast("Started \(targetName)")
            dismiss()
        } catch {
            PulsarHaptics.warning()
            errorText = error.localizedDescription
        }
    }
}
