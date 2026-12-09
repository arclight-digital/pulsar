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

    var body: some View {
        NavigationStack {
            Form {
                Section("Session") {
                    Picker("Agent", selection: $agent) {
                        ForEach(agents, id: \.self) { a in
                            Text(a).tag(a)
                        }
                    }
                    TextField("Session name, such as fix-auth", text: $name)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    TextField("Project directory", text: $directory)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                }

                Section("Options") {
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
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Start") {
                        Task { await start() }
                    }
                    .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || isStarting)
                }
            }
        }
    }

    private func start() async {
        isStarting = true
        errorText = nil
        defer { isStarting = false }
        let cleanName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        do {
            try await appState.transport(for: host).startSession(
                agent: agent,
                name: cleanName,
                directory: directory,
                worktree: worktree,
                sandbox: sandbox
            )
            await appState.refresh()
            appState.selectedSessionName = cleanName
            dismiss()
        } catch {
            errorText = error.localizedDescription
        }
    }
}
