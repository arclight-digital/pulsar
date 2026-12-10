import SwiftTerm
import SwiftUI
import UIKit

/// Hosts a SwiftTerm `TerminalView` attached to a remote Pulsar tmux session
/// over SSH, paired with a mobile prompt composer and a tactile key strip.
struct TerminalContainerView: View {
    @EnvironmentObject private var appState: AppState
    let transport: any PulsarTransport
    let sessionName: String

    @StateObject private var bridge = TerminalBridge()
    @Environment(\.scenePhase) private var scenePhase

    @AppStorage("pulsar.terminal.fontSize") private var fontSize: Double = 13
    @State private var showComposer = false
    @State private var composerText = ""
    @State private var ctrlArmed = false
    @FocusState private var composerFocused: Bool

    var body: some View {
        VStack(spacing: 0) {
            ZStack(alignment: .topTrailing) {
                SwiftTermViewRepresentable(bridge: bridge, fontSize: CGFloat(fontSize))
                    .ignoresSafeArea(.keyboard, edges: .bottom)

                connectionPill
                    .padding(10)
            }

            if showComposer {
                promptComposer
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }

            accessoryBar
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
        // Use bracketed paste when multi-line so agents treat it as one block.
        let payload = text.contains("\n") ? "\u{1B}[200~\(text)\u{1B}[201~" : text
        bridge.send(Data(payload.utf8))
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

    /// Multi-line native iOS prompt composer: supports dictation, autocorrect,
    /// and clean editing before sending into the raw VT100 agent prompt.
    private var promptComposer: some View {
        PulsarGlassGroup(spacing: 8) {
            HStack(alignment: .bottom, spacing: 8) {
                TextField("Write a prompt for \(sessionName)…", text: $composerText, axis: .vertical)
                    .focused($composerFocused)
                    .lineLimit(1...5)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 9)
                    .pulsarGlass(in: RoundedRectangle(cornerRadius: 20, style: .continuous))

                Button {
                    let trimmed = composerText.trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !trimmed.isEmpty else { return }
                    PulsarHaptics.tap()
                    let payload = trimmed.contains("\n")
                        ? "\u{1B}[200~\(trimmed)\u{1B}[201~\r"
                        : "\(trimmed)\r"
                    bridge.send(Data(payload.utf8))
                    composerText = ""
                    withAnimation(.snappy(duration: 0.2)) {
                        showComposer = false
                    }
                } label: {
                    Label("Send prompt", systemImage: "arrow.up")
                        .labelStyle(.iconOnly)
                        .font(.body.weight(.bold))
                        .frame(width: 28, height: 28)
                }
                .pulsarGlassButton(prominent: true)
                .buttonBorderShape(.circle)
                .disabled(composerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            .padding(.horizontal, 10)
            .padding(.top, 8)
            .padding(.bottom, 2)
        }
    }

    private var accessoryBar: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            PulsarGlassGroup(spacing: 6) {
                HStack(spacing: 6) {
                    Button {
                        PulsarHaptics.selection()
                        withAnimation(.snappy(duration: 0.2)) {
                            showComposer.toggle()
                        }
                        if showComposer {
                            composerFocused = true
                        }
                    } label: {
                        Label("Compose", systemImage: showComposer ? "keyboard.chevron.compact.down" : "text.bubble")
                            .font(.pulsarMono(.caption, size: 12).weight(.semibold))
                    }
                    .pulsarGlassButton(prominent: showComposer)

                    // Sticky Ctrl modifier
                    Button {
                        PulsarHaptics.selection()
                        ctrlArmed.toggle()
                        bridge.ctrlArmed = ctrlArmed
                    } label: {
                        Text("ctrl")
                            .font(.pulsarMono(.caption, size: 12).weight(.semibold))
                            .frame(minWidth: 30)
                    }
                    .pulsarGlassButton(prominent: ctrlArmed)
                    .accessibilityLabel(ctrlArmed ? "Control armed" : "Control modifier")

                    keyButton("esc", bytes: [0x1B], label: "Escape")
                    keyButton("tab", bytes: [0x09], label: "Tab")
                    keyButton("⇧tab", bytes: [0x1B, 0x5B, 0x5A], label: "Shift Tab")
                    keyButton("^C", bytes: [0x03], label: "Control C")
                    keyButton("^D", bytes: [0x04], label: "Control D")
                    keyButton(systemImage: "arrow.up", bytes: [0x1B, 0x5B, 0x41], label: "Up arrow")
                    keyButton(systemImage: "arrow.down", bytes: [0x1B, 0x5B, 0x42], label: "Down arrow")
                    keyButton(systemImage: "arrow.left", bytes: [0x1B, 0x5B, 0x44], label: "Left arrow")
                    keyButton(systemImage: "arrow.right", bytes: [0x1B, 0x5B, 0x43], label: "Right arrow")

                    Menu {
                        Section("Navigation") {
                            fnItem("Home", seq: "\u{1B}[H")
                            fnItem("End", seq: "\u{1B}[F")
                            fnItem("Page Up", seq: "\u{1B}[5~")
                            fnItem("Page Down", seq: "\u{1B}[6~")
                        }
                        Section("Function keys") {
                            fnItem("F1", seq: "\u{1B}OP")
                            fnItem("F2", seq: "\u{1B}OQ")
                            fnItem("F3", seq: "\u{1B}OR")
                            fnItem("F4", seq: "\u{1B}OS")
                            fnItem("F5", seq: "\u{1B}[15~")
                            fnItem("F6", seq: "\u{1B}[17~")
                            fnItem("F7", seq: "\u{1B}[18~")
                            fnItem("F8", seq: "\u{1B}[19~")
                            fnItem("F9", seq: "\u{1B}[20~")
                            fnItem("F10", seq: "\u{1B}[21~")
                            fnItem("F11", seq: "\u{1B}[23~")
                            fnItem("F12", seq: "\u{1B}[24~")
                        }
                    } label: {
                        Text("fn")
                            .font(.pulsarMono(.caption, size: 12).weight(.medium))
                            .frame(minWidth: 24)
                    }
                    .pulsarGlassButton()
                    .accessibilityLabel("Function and navigation keys")

                    Button {
                        PulsarHaptics.tap()
                        if let text = UIPasteboard.general.string {
                            let payload = text.contains("\n") ? "\u{1B}[200~\(text)\u{1B}[201~" : text
                            bridge.send(Data(payload.utf8))
                        }
                    } label: {
                        Label("Paste", systemImage: "doc.on.clipboard")
                            .font(.pulsarMono(.caption, size: 12))
                    }
                    .pulsarGlassButton()

                    Button {
                        PulsarHaptics.tap()
                        fontSize = max(10, fontSize - 1)
                    } label: {
                        Text("A-")
                            .font(.pulsarMono(.caption, size: 12))
                    }
                    .pulsarGlassButton()
                    .accessibilityLabel("Smaller terminal text")

                    Button {
                        PulsarHaptics.tap()
                        fontSize = min(19, fontSize + 1)
                    } label: {
                        Text("A+")
                            .font(.pulsarMono(.caption, size: 12))
                    }
                    .pulsarGlassButton()
                    .accessibilityLabel("Larger terminal text")
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 8)
            }
        }
        .onChange(of: bridge.ctrlArmed) { _, armed in
            ctrlArmed = armed
        }
    }

    private func keyButton(_ title: String, bytes: [UInt8], label: String) -> some View {
        Button {
            PulsarHaptics.tap()
            bridge.send(Data(bytes))
        } label: {
            Text(title)
                .font(.pulsarMono(.caption, size: 12).weight(.medium))
                .frame(minWidth: 26)
        }
        .pulsarGlassButton()
        .accessibilityLabel(label)
    }

    private func keyButton(systemImage: String, bytes: [UInt8], label: String) -> some View {
        Button {
            PulsarHaptics.tap()
            bridge.send(Data(bytes))
        } label: {
            Image(systemName: systemImage)
                .font(.caption.weight(.semibold))
                .frame(minWidth: 20)
        }
        .pulsarGlassButton()
        .accessibilityLabel(label)
    }

    private func fnItem(_ title: String, seq: String) -> some View {
        Button(title) {
            PulsarHaptics.tap()
            bridge.send(Data(seq.utf8))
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

    @Published var status: ConnectionStatus = .connecting
    @Published var ctrlArmed = false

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

    func send(_ data: Data) {
        handle?.send(data)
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
/// `TerminalAccessory` bar so only Pulsar's single glass key strip appears.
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
