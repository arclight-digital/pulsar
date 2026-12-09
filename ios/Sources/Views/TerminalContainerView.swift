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
            HStack(spacing: 8) {
                keyButton("Esc", bytes: [0x1B])
                keyButton("Tab", bytes: [0x09])
                keyButton("Ctrl+C", bytes: [0x03])
                keyButton("Ctrl+D", bytes: [0x04])
                keyButton("↑", bytes: [0x1B, 0x5B, 0x41])
                keyButton("↓", bytes: [0x1B, 0x5B, 0x42])
                keyButton("←", bytes: [0x1B, 0x5B, 0x44])
                keyButton("→", bytes: [0x1B, 0x5B, 0x43])
                Button("Paste") {
                    if let text = UIPasteboard.general.string {
                        bridge.send(Data(text.utf8))
                    }
                }
                .buttonStyle(.bordered)
                .font(.caption.monospaced())
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
        }
        .background(.bar)
    }

    private func keyButton(_ label: String, bytes: [UInt8]) -> some View {
        Button(label) {
            bridge.send(Data(bytes))
        }
        .buttonStyle(.bordered)
        .font(.caption.monospaced())
    }
}

@MainActor
final class TerminalBridge: NSObject, ObservableObject, TerminalViewDelegate {
    @Published var isConnected = false
    weak var terminalView: TerminalView?
    private var handle: TerminalStreamHandle?
    private var lastCols = 80
    private var lastRows = 24

    func connect(transport: any PulsarTransport, sessionName: String) async {
        disconnect()
        let cols = terminalView?.getTerminal().cols ?? lastCols
        let rows = terminalView?.getTerminal().rows ?? lastRows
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
        view.font = UIFont.monospacedSystemFont(ofSize: 13, weight: .regular)
        view.nativeForegroundColor = UIColor.label
        view.nativeBackgroundColor = UIColor.systemBackground
        bridge.terminalView = view
        return view
    }

    func updateUIView(_ uiView: TerminalView, context: Context) {}
}
