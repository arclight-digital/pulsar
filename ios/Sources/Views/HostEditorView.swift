import SwiftUI
import VisionKit

struct HostEditorView: View {
    @Environment(\.dismiss) private var dismiss
    let existing: HostConfig?
    /// A pairing code to use straight away (a pulsar-pair:// link the Camera opened).
    var initialCode: String? = nil
    var existingHosts: [HostConfig] = []
    let onSave: (HostConfig) -> Void

    @State private var label: String = ""
    @State private var hostname: String = ""
    @State private var port: String = "22"
    @State private var username: String = ""
    @State private var publicKeyText: String = ""
    @State private var copied = false

    @State private var showingScanner = false
    @State private var pairing = false
    @State private var pairingMachine: String?
    @State private var pairingError: String?
    @State private var showManual = false
    /// A code from a link opened outside the app, waiting for a yes: a web
    /// page can open one too, and it would name a machine of its own choosing.
    @State private var confirming: PairingCode?

    private let keyID = "pulsar-default-ed25519"

    var body: some View {
        NavigationStack {
            Form {
                if existing == nil {
                    pairSection
                }
                if existing != nil || showManual {
                    manualSections
                } else {
                    Section {
                        Button("Set it up by hand instead") { showManual = true }
                            .foregroundStyle(PulsarPalette.muted)
                    }
                    .listRowBackground(Color.clear)
                }
            }
            .pulsarListGround()
            .navigationTitle(existing == nil ? "Add machine" : "Edit machine")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                if existing != nil || showManual {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Save") { saveManual() }
                            .disabled(hostname.isEmpty || username.isEmpty)
                    }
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
            .task {
                if let initialCode, existing == nil {
                    do {
                        confirming = try PairingCode(initialCode)
                    } catch {
                        pairingError = error.localizedDescription
                    }
                }
            }
            .fullScreenCover(isPresented: $showingScanner) {
                PairingScanner { text in
                    showingScanner = false
                    Task { await pair(with: text) }
                } onCancel: {
                    showingScanner = false
                }
            }
        }
    }

    // MARK: - Pairing

    @ViewBuilder
    private var pairSection: some View {
        if let code = confirming, !pairing {
            Section {
                LabeledContent("Machine", value: code.machine)
                LabeledContent("User", value: code.user)
                LabeledContent("Addresses") {
                    Text(code.addresses.joined(separator: ", "))
                        .font(.pulsarMono(.caption, size: 12))
                }
                VStack(alignment: .leading, spacing: 4) {
                    Text("Host key")
                    Text(code.hostKeyFingerprint)
                        .font(.pulsarMono(.caption2, size: 11))
                        .foregroundStyle(PulsarPalette.muted)
                        .textSelection(.enabled)
                }
                Button {
                    confirming = nil
                    Task { await pair(code) }
                } label: {
                    Label("Pair with \(code.machine)", systemImage: "checkmark.shield")
                        .font(.body.weight(.semibold))
                }
                Button("Don't pair", role: .cancel) { confirming = nil }
            } header: {
                Text("A link asks to pair")
            } footer: {
                Text("Pair only if you just showed this code with Pair a Phone on your own machine. Anything else, a web page or a message, could name a machine that isn't yours.")
            }
        }
        Section {
            if pairing {
                HStack(spacing: 12) {
                    ProgressView()
                    Text(pairingMachine.map { "Pairing with \($0)" } ?? "Pairing")
                }
            } else {
                Button {
                    pairingError = nil
                    showingScanner = true
                } label: {
                    Label("Scan pairing code", systemImage: "qrcode.viewfinder")
                        .font(.body.weight(.semibold))
                }
                Button {
                    pairingError = nil
                    Task { await pair(with: UIPasteboard.general.string ?? "") }
                } label: {
                    Label("Paste pairing code", systemImage: "doc.on.clipboard")
                }
            }
            if let pairingError {
                Label(pairingError, systemImage: "exclamationmark.triangle.fill")
                    .font(.footnote)
                    .foregroundStyle(PulsarPalette.red)
            }
        } header: {
            Text("Pair with a code")
        } footer: {
            Text("On the machine, open Agents, then Preferences, then Pair a Phone. Or run pulsar machine pair in a terminal there.")
        }
    }

    private func pair(with text: String) async {
        pairingError = nil
        do {
            await pair(try PairingCode(text))
        } catch {
            pairingError = error.localizedDescription
        }
    }

    private func pair(_ code: PairingCode) async {
        pairingError = nil
        pairing = true
        pairingMachine = code.machine
        defer {
            pairing = false
            pairingMachine = nil
        }
        do {
            var host = try await PhonePairing.pair(code, keyID: keyID)
            // pairing a machine again replaces it, rather than listing it twice
            if let same = existingHosts.first(where: { $0.hostKey == host.hostKey && $0.username == host.username }) {
                host.id = same.id
            }
            onSave(host)
            dismiss()
        } catch {
            pairingError = error.localizedDescription
        }
    }

    // MARK: - By hand

    @ViewBuilder
    private var manualSections: some View {
        Section("Machine") {
            TextField("Name, such as Pi 4 or Desktop", text: $label)
            TextField("Hostname or Tailscale address", text: $hostname)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .keyboardType(.URL)
            TextField("Username", text: $username)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
            TextField("SSH port", text: $port)
                .keyboardType(.numberPad)
        }

        if existing?.hostKey == nil {
            Section {
                Text(publicKeyText.isEmpty ? "Making an Ed25519 key" : publicKeyText)
                    .font(.pulsarMono(.caption2, size: 11))
                    .textSelection(.enabled)
                    .lineLimit(4)

                Button {
                    UIPasteboard.general.string = publicKeyText
                    copied = true
                } label: {
                    Label(copied ? "Copied" : "Copy public key", systemImage: copied ? "checkmark" : "doc.on.doc")
                }
                .disabled(publicKeyText.isEmpty)
            } header: {
                Text("This phone's SSH key")
            } footer: {
                Text("Add this line to ~/.ssh/authorized_keys on the machine. Pulsar leaves its SSH server off; turn it on there with sudo systemctl enable --now sshd.")
            }
        } else {
            Section {
                Label("Paired. This machine's host key is pinned.", systemImage: "checkmark.shield")
                    .foregroundStyle(PulsarPalette.green)
            }
        }
    }

    private func saveManual() {
        let trimmedHost = hostname.trimmingCharacters(in: .whitespacesAndNewlines)
        var config = HostConfig(
            id: existing?.id ?? UUID(),
            label: label.isEmpty ? hostname : label,
            hostname: trimmedHost,
            port: Int(port) ?? 22,
            username: username.trimmingCharacters(in: .whitespacesAndNewlines),
            keyID: existing?.keyID ?? keyID,
            isDemo: false
        )
        // the pinned key and other addresses stay while it's the same machine
        if let existing, existing.hostname == trimmedHost || existing.otherAddresses?.contains(trimmedHost) == true {
            config.hostKey = existing.hostKey
            config.otherAddresses = existing.otherAddresses?.filter { $0 != trimmedHost }
        }
        onSave(config)
        dismiss()
    }
}

/// The camera, looking for a pulsar-pair:// QR code.
private struct PairingScanner: View {
    let onCode: (String) -> Void
    let onCancel: () -> Void

    var body: some View {
        NavigationStack {
            Group {
                if DataScannerViewController.isSupported && DataScannerViewController.isAvailable {
                    ScannerRepresentable(onCode: onCode)
                        .ignoresSafeArea()
                        .overlay(alignment: .bottom) {
                            Text("Point the camera at the code on your Pulsar machine")
                                .font(.subheadline.weight(.medium))
                                .padding(.horizontal, 16)
                                .padding(.vertical, 10)
                                .pulsarGlass(in: Capsule())
                                .padding(.bottom, 40)
                        }
                } else {
                    ContentUnavailableView(
                        "No camera here",
                        systemImage: "camera",
                        description: Text("Copy the code from the machine and use Paste pairing code instead.")
                    )
                }
            }
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel", action: onCancel)
                }
            }
        }
    }
}

private struct ScannerRepresentable: UIViewControllerRepresentable {
    let onCode: (String) -> Void

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let vc = DataScannerViewController(
            recognizedDataTypes: [.barcode(symbologies: [.qr])],
            qualityLevel: .balanced,
            isHighlightingEnabled: true
        )
        vc.delegate = context.coordinator
        try? vc.startScanning()
        return vc
    }

    func updateUIViewController(_ vc: DataScannerViewController, context: Context) {}

    func makeCoordinator() -> Coordinator { Coordinator(onCode: onCode) }

    final class Coordinator: NSObject, DataScannerViewControllerDelegate {
        let onCode: (String) -> Void
        private var done = false

        init(onCode: @escaping (String) -> Void) { self.onCode = onCode }

        func dataScanner(_ scanner: DataScannerViewController, didAdd items: [RecognizedItem], allItems: [RecognizedItem]) {
            guard !done else { return }
            for item in items {
                if case .barcode(let code) = item, let text = code.payloadStringValue,
                   text.hasPrefix("\(PairingCode.scheme)://") {
                    done = true
                    scanner.stopScanning()
                    onCode(text)
                    return
                }
            }
        }
    }
}
