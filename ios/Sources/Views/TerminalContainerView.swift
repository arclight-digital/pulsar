import SwiftTerm
import SwiftUI
import UIKit

/// Hosts a SwiftTerm `TerminalView` attached to a remote Pulsar tmux session
/// over SSH (`PULSAR_AGENT_VIEW=1`, hiding tmux's own status bar), paired with
/// Pulsar's compact `TerminalStatusBar` and `TerminalAccessoryBar`.
struct TerminalContainerView: View {
    @EnvironmentObject private var appState: AppState
    let host: HostConfig
    let session: PulsarSession
    let transport: any PulsarTransport
    let unreadMessages: Int
    let onOpenChanges: () -> Void
    let onOpenInbox: () -> Void

    @StateObject private var bridge = TerminalBridge()
    @Environment(\.scenePhase) private var scenePhase

    @AppStorage("pulsar.terminal.fontSize") private var fontSize: Double = 13
    @State private var showComposer = false
    @State private var composerText = ""
    @FocusState private var composerFocused: Bool

    private var sessionName: String { session.name }

    var body: some View {
        VStack(spacing: 0) {
            // Keep keyboard safe-area respected so TerminalView resizes
            // above the status bar, accessory bar, and keyboard.
            SwiftTermViewRepresentable(bridge: bridge, fontSize: CGFloat(fontSize))

            TerminalStatusBar(
                host: host,
                session: session,
                connectionStatus: bridge.status,
                unreadMessages: unreadMessages,
                onReconnect: {
                    Task { await bridge.connect(transport: transport, sessionName: sessionName) }
                },
                onOpenChanges: onOpenChanges,
                onOpenInbox: onOpenInbox
            )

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
}

/// Pulsar's compact, mobile-first status strip beneath the terminal, replacing
/// tmux's hidden bar (`PULSAR_AGENT_VIEW=1`). Non-scrolling single row with
/// zero duplication of the top header or tabs; tapping opens full session
/// telemetry in a sheet.
private struct TerminalStatusBar: View {
    let host: HostConfig
    let session: PulsarSession
    let connectionStatus: TerminalBridge.ConnectionStatus
    let unreadMessages: Int
    let onReconnect: () -> Void
    let onOpenChanges: () -> Void
    let onOpenInbox: () -> Void

    @State private var showingDetails = false

    private static let barBg = SwiftUI.Color(uiColor: UIColor(hex: 0x13172B))
    private static let borderColor = SwiftUI.Color(uiColor: UIColor(hex: 0x2E3459))
    private static let starColor = SwiftUI.Color(uiColor: UIColor(hex: 0xEDF1FA))
    private static let dimColor = SwiftUI.Color(uiColor: UIColor(hex: 0xB9BFD3))
    private static let mutedColor = SwiftUI.Color(uiColor: UIColor(hex: 0x949AB3))
    private static let accentColor = SwiftUI.Color(uiColor: UIColor(hex: 0x3ECBFF))
    private static let orangeColor = SwiftUI.Color(uiColor: UIColor(hex: 0xFFA873))
    private static let orangeSoft = SwiftUI.Color(uiColor: UIColor(hex: 0x36221D))
    private static let redColor = SwiftUI.Color(uiColor: UIColor(hex: 0xFF7594))

    var body: some View {
        HStack(spacing: 8) {
            // Leading cluster: live state + short model/agent name
            HStack(spacing: 6) {
                stateLead
                Text("·")
                    .font(.caption.weight(.bold))
                    .foregroundStyle(Self.mutedColor)
                Text(session.usage?.shortModelName ?? session.agent ?? "Shell")
                    .font(.pulsarDisplay(.caption, size: 11.5).weight(.semibold))
                    .foregroundStyle(Self.starColor)
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            // Trailing cluster: compact context gauge + quiet icons + expand cue
            HStack(spacing: 6) {
                if let pct = session.usage?.contextPercent {
                    compactContext(percent: pct)
                } else if let ctxText = session.usage?.formattedContext {
                    Text(ctxText)
                        .font(.pulsarMono(.caption2, size: 11).weight(.medium))
                        .monospacedDigit()
                        .foregroundStyle(Self.dimColor)
                }

                if session.usage?.modeInfo?.warn == true {
                    Image(systemName: "exclamationmark.shield")
                        .font(.caption2)
                        .foregroundStyle(Self.orangeColor)
                        .accessibilityLabel("Permission mode: Never asks")
                }

                if session.isSandboxed {
                    Image(systemName: "lock.shield")
                        .font(.caption2)
                        .foregroundStyle(Self.dimColor)
                        .accessibilityLabel("Sandboxed")
                }

                if session.isWorktree {
                    Image(systemName: "arrow.triangle.branch")
                        .font(.caption2)
                        .foregroundStyle(Self.dimColor)
                        .accessibilityLabel("Worktree \(session.name)")
                }

                Image(systemName: "chevron.up")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(Self.mutedColor)
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 5)
        .frame(maxWidth: .infinity, minHeight: 30)
        .background(Self.barBg)
        .overlay(alignment: .top) {
            Rectangle().fill(Self.borderColor).frame(height: 1)
        }
        .contentShape(Rectangle())
        .onTapGesture {
            PulsarHaptics.selection()
            showingDetails = true
        }
        .environment(\.colorScheme, .dark)
        .sheet(isPresented: $showingDetails) {
            SessionDetailsSheet(
                host: host,
                session: session,
                connectionStatus: connectionStatus,
                unreadMessages: unreadMessages,
                onReconnect: {
                    showingDetails = false
                    onReconnect()
                },
                onOpenChanges: {
                    showingDetails = false
                    onOpenChanges()
                },
                onOpenInbox: {
                    showingDetails = false
                    onOpenInbox()
                }
            )
            .presentationDetents([.medium, .large])
            .presentationDragIndicator(.visible)
        }
    }

    @ViewBuilder
    private var stateLead: some View {
        switch connectionStatus {
        case .connecting:
            HStack(spacing: 6) {
                ProgressView()
                    .controlSize(.mini)
                    .tint(Self.accentColor)
                Text("Attaching")
                    .font(.pulsarMono(.caption2, size: 11).weight(.medium))
                    .foregroundStyle(Self.dimColor)
            }
        case .disconnected:
            Button {
                PulsarHaptics.tap()
                onReconnect()
            } label: {
                HStack(spacing: 5) {
                    Circle().fill(Self.orangeColor).frame(width: 6, height: 6)
                    Text("Reconnect")
                        .font(.pulsarMono(.caption2, size: 10.5).weight(.semibold))
                        .foregroundStyle(Self.orangeColor)
                }
                .padding(.horizontal, 7)
                .padding(.vertical, 2)
                .background(Self.orangeSoft, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                        .strokeBorder(Self.orangeColor.opacity(0.65), lineWidth: 1)
                )
            }
            .buttonStyle(.plain)
        case .connected:
            let isWaiting = session.state == .waiting
            let isRunning = session.state == .running
            HStack(spacing: 6) {
                Circle()
                    .fill(isWaiting ? Self.accentColor : (isRunning ? Self.accentColor.opacity(0.65) : Self.mutedColor))
                    .frame(width: 7, height: 7)
                    .shadow(color: isWaiting ? Self.accentColor.opacity(0.45) : .clear, radius: 4)
                Text(session.statusPhrase)
                    .font(.pulsarDisplay(.caption, size: 11.5).weight(isWaiting ? .bold : .medium))
                    .foregroundStyle(isWaiting ? Self.accentColor : (isRunning ? Self.starColor : Self.dimColor))
            }
        }
    }

    private func compactContext(percent: Double) -> some View {
        let pctColor: Color = percent >= 90
            ? Self.redColor
            : (percent >= 75 ? Self.orangeColor : Self.dimColor)

        return HStack(spacing: 5) {
            ContextMeterBar(percent: percent, width: 28)
            Text("\(Int(percent.rounded()))%")
                .font(.pulsarMono(.caption2, size: 11).weight(.semibold))
                .monospacedDigit()
                .foregroundStyle(pctColor)
        }
    }
}

private struct SessionDetailsSheet: View {
    let host: HostConfig
    let session: PulsarSession
    let connectionStatus: TerminalBridge.ConnectionStatus
    let unreadMessages: Int
    let onReconnect: () -> Void
    let onOpenChanges: () -> Void
    let onOpenInbox: () -> Void

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 10) {
                    SessionGlyph(seed: session.iconSeed, state: session.state, size: 34)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(session.displayTitle)
                            .font(.pulsarDisplay(.headline, size: 16).weight(.semibold))
                            .foregroundStyle(PulsarPalette.star)
                            .lineLimit(1)
                        Text(session.statusPhrase)
                            .font(.caption.weight(session.state == .waiting ? .semibold : .medium))
                            .foregroundStyle(session.state == .waiting ? PulsarPalette.accent : PulsarPalette.muted)
                    }
                }

                if let ctxTokens = session.usage?.formattedContext {
                    let pct = session.usage?.contextPercent
                    let window = session.usage?.formattedContextWindow
                    VStack(alignment: .leading, spacing: 8) {
                        HStack {
                            Text("Context")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(PulsarPalette.muted)
                            Spacer()
                            Text(window != nil && pct != nil ? "\(ctxTokens) / \(window!) · \(Int(pct!.rounded()))%" : ctxTokens)
                                .font(.pulsarMono(.caption, size: 12).weight(.semibold))
                                .foregroundStyle(pct != nil && pct! >= 90 ? PulsarPalette.red : (pct != nil && pct! >= 75 ? PulsarPalette.orange : PulsarPalette.star))
                        }
                        if let pct {
                            GeometryReader { geo in
                                ContextMeterBar(percent: pct, width: geo.size.width)
                            }
                            .frame(height: 5)
                        }
                    }
                    .padding(14)
                    .pulsarGlass(in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                }

                VStack(alignment: .leading, spacing: 8) {
                    let modelSummary = [session.usage?.shortModelName, session.agent]
                        .compactMap { $0 }
                        .reduce(into: [String]()) { if !$0.contains($1) { $0.append($1) } }
                        .joined(separator: " · ")
                    if !modelSummary.isEmpty {
                        detailRow("Model", value: modelSummary)
                    }
                    if let mode = session.usage?.modeInfo {
                        detailRow("Permissions", value: mode.label, highlight: mode.warn ? PulsarPalette.orange : nil)
                    }
                    detailRow("Sandbox", value: session.isSandboxed ? "Sandboxed" : "Host")
                    if session.isWorktree {
                        detailRow("Branch", value: session.name, mono: true)
                    }
                    if let dir = session.dir, !dir.isEmpty {
                        detailRow("Folder", value: dir, mono: true)
                    }
                    if let account = session.account, !account.isEmpty {
                        detailRow("Account", value: account)
                    }
                    detailRow("Machine", value: host.isDemo ? host.label : "\(host.label) (\(host.hostname))")
                }
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .pulsarGlass(in: RoundedRectangle(cornerRadius: 16, style: .continuous))

                HStack(spacing: 8) {
                    Button(action: onOpenChanges) {
                        Label(session.snapshots > 0 ? "Changes (\(session.snapshots))" : "Changes", systemImage: "doc.text.magnifyingglass")
                            .font(.caption.weight(.semibold))
                    }
                    .pulsarGlassButton()

                    Button(action: onOpenInbox) {
                        Label(unreadMessages > 0 ? "Inbox (\(unreadMessages))" : "Inbox", systemImage: "tray")
                            .font(.caption.weight(.semibold))
                    }
                    .pulsarGlassButton()

                    Button(action: onReconnect) {
                        Label(connectionStatus == .disconnected ? "Reconnect" : "Reattach", systemImage: "arrow.clockwise")
                            .font(.caption.weight(.semibold))
                    }
                    .pulsarGlassButton()
                }
            }
            .padding(20)
        }
        .background(PulsarBackdrop())
    }

    private func detailRow(_ label: String, value: String, mono: Bool = false, highlight: Color? = nil) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text(label)
                .font(.caption.weight(.semibold))
                .foregroundStyle(PulsarPalette.muted)
                .frame(width: 84, alignment: .leading)
            Text(value)
                .font(mono ? .pulsarMono(.caption, size: 12) : .subheadline)
                .foregroundStyle(highlight ?? PulsarPalette.star)
                .textSelection(.enabled)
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
