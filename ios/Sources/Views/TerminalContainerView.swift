import SwiftTerm
import SwiftUI
import UIKit

/// Hosts a SwiftTerm `TerminalView` attached to a remote Pulsar tmux session
/// over SSH, with a mobile keyboard accessory bar for Esc/Tab/Ctrl/arrows.
struct TerminalContainerView: View {
    let transport: any PulsarTransport
    let sessionName: String

    @StateObject private var bridge = TerminalBridge()
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        VStack(spacing: 0) {
            SwiftTermViewRepresentable(bridge: bridge)
                .ignoresSafeArea(.keyboard, edges: .bottom)

            accessoryBar
        }
        .task {
            await bridge.connect(transport: transport, sessionName: sessionName)
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .active && !bridge.isConnected {
                Task { await bridge.connect(transport: transport, sessionName: sessionName) }
            }
        }
        .onDisappear {
            bridge.disconnect()
        }
    }

    private var accessoryBar: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            PulsarGlassGroup(spacing: 6) {
                HStack(spacing: 6) {
                    keyButton("esc", bytes: [0x1B], label: "Escape")
                    keyButton("tab", bytes: [0x09], label: "Tab")
                    keyButton("^C", bytes: [0x03], label: "Control C")
                    keyButton("^D", bytes: [0x04], label: "Control D")
                    keyButton(systemImage: "arrow.up", bytes: [0x1B, 0x5B, 0x41], label: "Up arrow")
                    keyButton(systemImage: "arrow.down", bytes: [0x1B, 0x5B, 0x42], label: "Down arrow")
                    keyButton(systemImage: "arrow.left", bytes: [0x1B, 0x5B, 0x44], label: "Left arrow")
                    keyButton(systemImage: "arrow.right", bytes: [0x1B, 0x5B, 0x43], label: "Right arrow")
                    Button {
                        if let text = UIPasteboard.general.string {
                            bridge.send(Data(text.utf8))
                        }
                    } label: {
                        Label("Paste", systemImage: "doc.on.clipboard")
                            .font(.pulsarMono(.caption, size: 13))
                    }
                    .pulsarGlassButton()
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 8)
            }
        }
        .background(SwiftUI.Color(uiColor: UIColor(hex: PulsarPalette.terminalBackground)))
    }

    private func keyButton(_ title: String, bytes: [UInt8], label: String) -> some View {
        Button {
            bridge.send(Data(bytes))
        } label: {
            Text(title)
                .font(.pulsarMono(.caption, size: 13).weight(.medium))
                .frame(minWidth: 28)
        }
        .pulsarGlassButton()
        .accessibilityLabel(label)
    }

    private func keyButton(systemImage: String, bytes: [UInt8], label: String) -> some View {
        Button {
            bridge.send(Data(bytes))
        } label: {
            Image(systemName: systemImage)
                .font(.caption.weight(.semibold))
                .frame(minWidth: 20)
        }
        .pulsarGlassButton()
        .accessibilityLabel(label)
    }
}

@MainActor
final class TerminalBridge: NSObject, ObservableObject, TerminalViewDelegate {
    @Published var isConnected = false
    weak var terminalView: TerminalView?
    private var handle: TerminalStreamHandle?
    private var lastCols = 80
    private var lastRows = 24
    /// Set while an attach is in flight, so the launch's scene-phase change
    /// and the view's task can't open two SSH attaches at once.
    private var connecting = false

    func connect(transport: any PulsarTransport, sessionName: String) async {
        guard !connecting else { return }
        connecting = true
        defer { connecting = false }
        disconnect()
        let cols = terminalView?.terminalDimensions.cols ?? lastCols
        let rows = terminalView?.terminalDimensions.rows ?? lastRows
        do {
            isConnected = true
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
                        self?.isConnected = false
                    }
                }
            )
            self.handle = stream
        } catch {
            isConnected = false
            let msg = "\r\n[connection failed: \(error.localizedDescription)]\r\n"
            terminalView?.feed(text: msg)
        }
    }

    func disconnect() {
        handle?.close()
        handle = nil
        isConnected = false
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
        let payload = Data(data)
        Task { @MainActor in
            self.handle?.send(payload)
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

private struct SwiftTermViewRepresentable: UIViewRepresentable {
    let bridge: TerminalBridge

    func makeUIView(context: Context) -> TerminalView {
        let view = TerminalView(frame: .zero)
        view.terminalDelegate = bridge
        view.font = PulsarFonts.uiMono(size: 13)
        view.nativeForegroundColor = UIColor(hex: PulsarPalette.terminalForeground)
        view.nativeBackgroundColor = UIColor(hex: PulsarPalette.terminalBackground)
        view.caretColor = UIColor(hex: PulsarPalette.terminalCaret)
        view.selectedTextBackgroundColor = UIColor(hex: PulsarPalette.terminalSelection)
        view.installColors(PulsarPalette.terminalANSI.map { SwiftTerm.Color(hex: $0) })
        view.overrideUserInterfaceStyle = .dark
        bridge.terminalView = view
        return view
    }

    func updateUIView(_ uiView: TerminalView, context: Context) {}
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
