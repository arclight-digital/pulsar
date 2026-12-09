import SwiftUI

struct HostEditorView: View {
    @Environment(\.dismiss) private var dismiss
    let existing: HostConfig?
    let onSave: (HostConfig) -> Void

    @State private var label: String = ""
    @State private var hostname: String = ""
    @State private var port: String = "22"
    @State private var username: String = ""
    @State private var publicKeyText: String = ""
    @State private var copied = false

    private let keyID = "pulsar-default-ed25519"

    var body: some View {
        NavigationStack {
            Form {
                Section("Pulsar Machine") {
                    TextField("Label (e.g. Pi 4 or Desktop)", text: $label)
                    TextField("Hostname or Tailscale IP", text: $hostname)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .keyboardType(.URL)
                    TextField("Username", text: $username)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    TextField("SSH Port", text: $port)
                        .keyboardType(.numberPad)
                }

                Section {
                    Text(publicKeyText.isEmpty ? "Generating Ed25519 key..." : publicKeyText)
                        .font(.caption2.monospaced())
                        .textSelection(.enabled)
                        .lineLimit(4)

                    Button {
                        UIPasteboard.general.string = publicKeyText
                        copied = true
                    } label: {
                        Label(copied ? "Copied to Clipboard" : "Copy Public Key", systemImage: copied ? "checkmark" : "doc.on.doc")
                    }
                    .disabled(publicKeyText.isEmpty)
                } header: {
                    Text("SSH Key (Keychain)")
                } footer: {
                    Text("Add this key to ~/.ssh/authorized_keys on your Pulsar machine.")
                }
            }
            .navigationTitle(existing == nil ? "Add Machine" : "Edit Machine")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") {
                        let config = HostConfig(
                            id: existing?.id ?? UUID(),
                            label: label.isEmpty ? hostname : label,
                            hostname: hostname.trimmingCharacters(in: .whitespacesAndNewlines),
                            port: Int(port) ?? 22,
                            username: username.trimmingCharacters(in: .whitespacesAndNewlines),
                            keyID: existing?.keyID ?? keyID,
                            isDemo: false
                        )
                        onSave(config)
                        dismiss()
                    }
                    .disabled(hostname.isEmpty || username.isEmpty)
                }
            }
            .onAppear {
                if let existing {
                    label = existing.label
                    hostname = existing.hostname
                    port = String(existing.port)
                    username = existing.username
                }
                publicKeyText = (try? KeychainStore.openSSHPublicKey(id: existing?.keyID ?? keyID)) ?? ""
            }
        }
    }
}
