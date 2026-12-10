import SwiftTerm
import SwiftUI
import UIKit

/// Hosts a SwiftTerm `TerminalView` attached to a remote Pulsar tmux session
/// over SSH, paired with `TerminalAccessoryBar`.
struct TerminalContainerView: View {
    @EnvironmentObject private var appState: AppState
    let transport: any PulsarTransport
    let sessionName: String

    @StateObject private var bridge = TerminalBridge()
    @Environment(\.scenePhase) private var scenePhase

    @AppStorage("pulsar.terminal.fontSize") private var fontSize: Double = 13
    @State private var showComposer = false
    @State private var composerText = ""
    @FocusState private var composerFocused: Bool

    var body: some View {
        VStack(spacing: 0) {
            ZStack(alignment: .topTrailing) {
                // Keep keyboard safe-area respected so TerminalView resizes
                // above the keyboard + accessory bar and the agent prompt stays visible.
                SwiftTermViewRepresentable(bridge: bridge, fontSize: CGFloat(fontSize))

                connectionPill
                    .padding(10)
            }

            TerminalAccessoryBar(
                sessionName: sessionName,
                bridge: bridge,
                fontSize: $fontSize,
                showComposer: $showComposer,
                composerText: $composerText,
                composerFocused: $composerFocused
            )
        }
        .background(SwiftUI.Color(uiColor: UIColor(hex: PulsarPalette.terminalBackground)))
        .task {
            await bridge.connect(transport: transport, sessionName: sessionName)
            deliverPendingPasteIfAny()
        }
        .onChange(of: appState.pendingTerminalText[sessionName]) { _, _ in
            deliverPendingPasteIfAny()
        }
        .onChange(of: bridge.status) { _, newStatus in
            if newStatus == .connected {
                deliverPendingPasteIfAny()
            }
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .active && bridge.status == .disconnected {
                Task { await bridge.connect(transport: transport, sessionName: sessionName) }
            }
        }
        .onDisappear {
            bridge.disconnect()
        }
    }

    private func deliverPendingPasteIfAny() {
        guard bridge.status == .connected,
              let text = appState.consumeTerminalPaste(for: sessionName) else { return }
        bridge.sendPaste(text)
    }

    @ViewBuilder
    private var connectionPill: some View {
        switch bridge.status {
        case .connected:
            EmptyView()
        case .connecting:
            HStack(spacing: 6) {
                ProgressView().controlSize(.mini)
                Text("Attaching")
                    .font(.pulsarMono(.caption2, size: 11))
                    .foregroundStyle(PulsarPalette.star)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            .pulsarGlass(in: Capsule())
        case .disconnected:
            Button {
                PulsarHaptics.tap()
                Task { await bridge.connect(transport: transport, sessionName: sessionName) }
            } label: {
                HStack(spacing: 6) {
                    Circle().fill(PulsarPalette.orange).frame(width: 7, height: 7)
                    Text("Disconnected · Tap to reconnect")
                        .font(.pulsarMono(.caption2, size: 11).weight(.medium))
                        .foregroundStyle(PulsarPalette.star)
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
            }
            .buttonStyle(.plain)
            .pulsarGlass(in: Capsule(), tint: PulsarPalette.orange.opacity(0.25), interactive: true)
        }
    }
}

@MainActor
final class TerminalBridge: NSObject, ObservableObject, TerminalViewDelegate {
    enum ConnectionStatus: Equatable {
        case connecting
        case connected
        case disconnected
    }

    enum Arrow {
        case up, down, left, right
    }

    @Published var status: ConnectionStatus = .connecting
    @Published var ctrlArmed = false
    @Published var altArmed = false

    weak var terminalView: TerminalView?
    private var handle: TerminalStreamHandle?
    private var lastCols = 80
    private var lastRows = 24
    private var connecting = false

    func connect(transport: any PulsarTransport, sessionName: String) async {
        guard !connecting else { return }
        connecting = true
        status = .connecting
        defer { connecting = false }
        disconnect(resetStatus: false)
        let cols = terminalView?.terminalDimensions.cols ?? lastCols
        let rows = terminalView?.terminalDimensions.rows ?? lastRows
        do {
            let stream = try await transport.attachTerminal(
                session: sessionName,
                cols: max(cols, 40),
                rows: max(rows, 12),
                onOutput: { [weak self] data in
                    let bytes = ArraySlice(data)
                    DispatchQueue.main.async {
                        self?.terminalView?.feed(byteArray: bytes)
                    }
                },
                onClose: { [weak self] in
                    DispatchQueue.main.async {
                        self?.status = .disconnected
                    }
                }
            )
            self.handle = stream
            self.status = .connected
        } catch {
            self.status = .disconnected
            let msg = "\r\n[connection failed: \(error.localizedDescription)]\r\n"
            terminalView?.feed(text: msg)
        }
    }

    func disconnect(resetStatus: Bool = true) {
        handle?.close()
        handle = nil
        if resetStatus {
            status = .disconnected
        }
    }

    // MARK: - Input & Modifiers

    func toggleCtrl() {
        ctrlArmed.toggle()
        if ctrlArmed { altArmed = false }
    }

    func toggleAlt() {
        altArmed.toggle()
        if altArmed { ctrlArmed = false }
    }

    func clearModifiers() {
        ctrlArmed = false
        altArmed = false
    }

    func send(_ data: Data) {
        handle?.send(data)
    }

    func sendBytes(_ bytes: [UInt8]) {
        handle?.send(Data(bytes))
    }

    func sendKeyWithModifiers(_ bytes: [UInt8]) {
        if altArmed {
            altArmed = false
            handle?.send(Data([0x1B] + bytes))
            return
        }
        ctrlArmed = false
        handle?.send(Data(bytes))
    }

    func sendArrow(_ arrow: Arrow) {
        // When Option is armed, Left/Right perform word-jump (ESC b / ESC f).
        if altArmed {
            altArmed = false
            switch arrow {
            case .left:  sendBytes([0x1B, 0x62]); return
            case .right: sendBytes([0x1B, 0x66]); return
            case .up:    sendBytes([0x1B, 0x5B, 0x31, 0x3B, 0x33, 0x41]); return
            case .down:  sendBytes([0x1B, 0x5B, 0x31, 0x3B, 0x33, 0x42]); return
            }
        }
        ctrlArmed = false
        switch arrow {
        case .up:    sendBytes([0x1B, 0x5B, 0x41])
        case .down:  sendBytes([0x1B, 0x5B, 0x42])
        case .left:  sendBytes([0x1B, 0x5B, 0x44])
        case .right: sendBytes([0x1B, 0x5B, 0x43])
        }
    }

    /// Sends text using bracketed paste when multi-line so coding agents keep it
    /// as a single input block instead of submitting on embedded newlines.
    func sendPaste(_ text: String) {
        clearModifiers()
        let payload = text.contains("\n") ? "\u{1B}[200~\(text)\u{1B}[201~" : text
        send(Data(payload.utf8))
    }

    func sendPrompt(_ text: String, submit: Bool) {
        clearModifiers()
        let body = text.contains("\n") ? "\u{1B}[200~\(text)\u{1B}[201~" : text
        let payload = submit ? "\(body)\r" : body
        send(Data(payload.utf8))
    }

    func showKeyboard() {
        terminalView?.becomeFirstResponder()
    }

    func hideKeyboard() {
        terminalView?.resignFirstResponder()
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
    }

    // MARK: - TerminalViewDelegate

    nonisolated func sizeChanged(source: TerminalView, newCols: Int, newRows: Int) {
        Task { @MainActor in
            self.lastCols = newCols
            self.lastRows = newRows
            self.handle?.resize(cols: newCols, rows: newRows)
        }
    }

    nonisolated func send(source: TerminalView, data: ArraySlice<UInt8>) {
        let raw = Data(data)
        Task { @MainActor in
            if self.ctrlArmed, raw.count == 1, let byte = raw.first {
                self.ctrlArmed = false
                let upper = byte >= 97 && byte <= 122 ? byte - 32 : byte
                if upper >= 64 && upper <= 95 {
                    self.handle?.send(Data([upper & 0x1F]))
                    return
                }
            }
            if self.altArmed, !raw.isEmpty {
                self.altArmed = false
                var prefixed = Data([0x1B])
                prefixed.append(raw)
                self.handle?.send(prefixed)
                return
            }
            self.handle?.send(raw)
        }
    }

    nonisolated func setTerminalTitle(source: TerminalView, title: String) {}
    nonisolated func hostCurrentDirectoryUpdate(source: TerminalView, directory: String?) {}
    nonisolated func scrolled(source: TerminalView, position: Double) {}
    nonisolated func requestOpenLink(source: TerminalView, link: String, params: [String: String]) {
        guard let url = URL(string: link) else { return }
        Task { @MainActor in UIApplication.shared.open(url) }
    }
    nonisolated func rangeChanged(source: TerminalView, startY: Int, endY: Int) {}
    nonisolated func clipboardCopy(source: TerminalView, content: Data) {
        if let str = String(data: content, encoding: .utf8) {
            Task { @MainActor in UIPasteboard.general.string = str }
        }
    }
}

/// Subclasses `TerminalView` to suppress SwiftTerm's built-in UIKit
/// `TerminalAccessory` bar so only Pulsar's single glass accessory bar appears.
private final class PulsarTerminalView: TerminalView {
    override var inputAccessoryView: UIView? {
        get { nil }
        set {}
    }
}

private struct SwiftTermViewRepresentable: UIViewRepresentable {
    let bridge: TerminalBridge
    let fontSize: CGFloat

    func makeUIView(context: Context) -> TerminalView {
        let view = PulsarTerminalView(frame: .zero)
        view.terminalDelegate = bridge
        view.font = PulsarFonts.uiMono(size: fontSize)
        view.nativeForegroundColor = UIColor(hex: PulsarPalette.terminalForeground)
        view.nativeBackgroundColor = UIColor(hex: PulsarPalette.terminalBackground)
        view.caretColor = UIColor(hex: PulsarPalette.terminalCaret)
        view.selectedTextBackgroundColor = UIColor(hex: PulsarPalette.terminalSelection)
        view.installColors(PulsarPalette.terminalANSI.map { SwiftTerm.Color(hex: $0) })
        view.overrideUserInterfaceStyle = .dark
        bridge.terminalView = view
        return view
    }

    func updateUIView(_ uiView: TerminalView, context: Context) {
        if uiView.font.pointSize != fontSize {
            uiView.font = PulsarFonts.uiMono(size: fontSize)
        }
    }
}

extension SwiftTerm.Color {
    convenience init(hex: UInt32) {
        self.init(
            red8: UInt16((hex >> 16) & 0xFF),
            green8: UInt16((hex >> 8) & 0xFF),
            blue8: UInt16(hex & 0xFF)
        )
    }
}
