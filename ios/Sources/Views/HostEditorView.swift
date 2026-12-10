import CryptoKit
import SwiftUI
import VisionKit

struct HostEditorView: View {
    @Environment(\.dismiss) private var dismiss
    let existing: HostConfig?
    /// A pairing code to use straight away (a pulsar-pair:// link the Camera opened).
    var initialCode: String? = nil
    var existingHosts: [HostConfig] = []
    let onSave: (HostConfig) -> Void
    var onDelete: (() -> Void)? = nil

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
    @State private var confirmDelete = false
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
                        Button("Set it up by hand instead") {
                            PulsarHaptics.tap()
                            showManual = true
                        }
                        .foregroundStyle(PulsarPalette.muted)
                    }
                    .listRowBackground(Color.clear)
                }

                if let existing, !existing.isDemo, onDelete != nil {
                    Section {
                        Button("Remove machine", role: .destructive) {
                            confirmDelete = true
                        }
                    }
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
            .confirmationDialog(
                "Remove \(existing?.label ?? "machine")?",
                isPresented: $confirmDelete,
                titleVisibility: .visible
            ) {
                Button("Remove", role: .destructive) {
                    PulsarHaptics.warning()
                    onDelete?()
                    dismiss()
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("This removes the machine from this device. To revoke its SSH access on the machine, remove it under Phones in Agents Preferences or run pulsar machine pair --revoke <name>.")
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
                    PulsarHaptics.success()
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
                    PulsarHaptics.tap()
                    confirming = nil
                    Task { await pair(code) }
                } label: {
                    Label("Pair with \(code.machine)", systemImage: "checkmark.shield")
                        .font(.body.weight(.semibold))
                }
                Button("Don't pair", role: .cancel) { confirming = nil }
            } header: {
                Text("Confirm pairing")
            } footer: {
                Text("Pair only if you just showed this code with Pair a Phone on your own machine. Anything else, a web page or a message, could name a machine that isn't yours.")
            }
        }
        Section {
            if pairing {
                HStack(spacing: 12) {
                    ProgressView()
                    Text(pairingMachine.map { "Pairing with \($0)…" } ?? "Pairing…")
                }
            } else {
                Button {
                    PulsarHaptics.tap()
                    pairingError = nil
                    showingScanner = true
                } label: {
                    Label("Scan pairing code", systemImage: "qrcode.viewfinder")
                        .font(.body.weight(.semibold))
                }
                Button {
                    PulsarHaptics.tap()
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
            Text("On the machine, open Agents → Preferences → Phones → Pair a Phone, or run pulsar machine pair.")
        }
    }

    private func pair(with text: String) async {
        pairingError = nil
        do {
            await pair(try PairingCode(text))
        } catch {
            PulsarHaptics.warning()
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
            if let same = existingHosts.first(where: { $0.hostKey == host.hostKey && $0.username == host.username }) {
                host.id = same.id
            }
            PulsarHaptics.success()
            onSave(host)
            dismiss()
        } catch {
            PulsarHaptics.warning()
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

        if let hostKey = existing?.hostKey {
            Section {
                Label("Paired · host key pinned", systemImage: "checkmark.shield.fill")
                    .foregroundStyle(PulsarPalette.green)
                    .font(.subheadline.weight(.semibold))
                Text(hostKeyFingerprint(hostKey))
                    .font(.pulsarMono(.caption2, size: 11))
                    .foregroundStyle(PulsarPalette.muted)
                    .textSelection(.enabled)
                if let others = existing?.otherAddresses, !others.isEmpty {
                    LabeledContent("Fallback") {
                        Text(others.joined(separator: ", "))
                            .font(.pulsarMono(.caption2, size: 11))
                            .foregroundStyle(PulsarPalette.muted)
                    }
                }
            } header: {
                Text("Host key")
            }
        } else {
            Section {
                Text(publicKeyText.isEmpty ? "Making an Ed25519 key" : publicKeyText)
                    .font(.pulsarMono(.caption2, size: 11))
                    .textSelection(.enabled)
                    .lineLimit(4)

                Button {
                    UIPasteboard.general.string = publicKeyText
                    PulsarHaptics.success()
                    copied = true
                } label: {
                    Label(copied ? "Copied" : "Copy public key", systemImage: copied ? "checkmark" : "doc.on.doc")
                }
                .disabled(publicKeyText.isEmpty)
            } header: {
                Text("This device's SSH key")
            } footer: {
                Text("Add this line to ~/.ssh/authorized_keys on the machine. Pulsar leaves SSH off by default. Enable it there with sudo systemctl enable --now sshd.")
            }
        }
    }

    private func hostKeyFingerprint(_ line: String) -> String {
        let blob = line.split(separator: " ").dropFirst().first.flatMap { Data(base64Encoded: String($0)) } ?? Data()
        let digest = Data(SHA256.hash(data: blob)).base64EncodedString()
        return "SHA256:" + digest.replacingOccurrences(of: "=", with: "")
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
        if let existing, existing.hostname == trimmedHost || existing.otherAddresses?.contains(trimmedHost) == true {
            config.hostKey = existing.hostKey
            config.otherAddresses = existing.otherAddresses?.filter { $0 != trimmedHost }
        }
        PulsarHaptics.success()
        onSave(config)
        dismiss()
    }
}

/// The camera, looking for a pulsar-pair:// QR code framed by Pulsar's
/// signature four corner focus brackets.
private struct PairingScanner: View {
    let onCode: (String) -> Void
    let onCancel: () -> Void

    var body: some View {
        NavigationStack {
            ZStack {
                if DataScannerViewController.isSupported && DataScannerViewController.isAvailable {
                    ScannerRepresentable(onCode: onCode)
                        .ignoresSafeArea()

                    FocusBracketsFrame(size: 236)

                    VStack {
                        Spacer()
                        VStack(spacing: 4) {
                            Text("Align the pairing QR code")
                                .font(.pulsarDisplay(.subheadline, size: 15).weight(.semibold))
                                .foregroundStyle(PulsarPalette.star)
                            Text("Agents → Preferences → Phones → Pair a Phone")
                                .font(.pulsarMono(.caption2, size: 11))
                                .foregroundStyle(PulsarPalette.muted)
                        }
                        .padding(.horizontal, 18)
                        .padding(.vertical, 12)
                        .pulsarGlass(in: RoundedRectangle(cornerRadius: 20, style: .continuous))
                        .padding(.bottom, 36)
                    }
                } else {
                    ZStack {
                        PulsarBackdrop()
                        ContentUnavailableView(
                            "No camera here",
                            systemImage: "camera",
                            description: Text("Copy the code from the machine and use Paste pairing code instead.")
                        )
                    }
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
