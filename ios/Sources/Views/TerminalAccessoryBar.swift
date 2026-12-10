import Combine
import SwiftUI
import UIKit

/// Tactile, three-zone terminal accessory bar tailored for coding agents on iOS:
/// - Leading pinned: Compose prompt (native dictation/multiline) + Esc
/// - Center scrollable: sticky Ctrl & Alt modifiers, Tab/Shift-Tab, Alt-Return
///   (newline without submitting), ^C/^D/^L, hold-to-repeat arrows, Fn/tmux
///   menu, Paste, and text-size menu
/// - Trailing pinned: Show/Hide keyboard toggle
struct TerminalAccessoryBar: View {
    let sessionName: String
    @ObservedObject var bridge: TerminalBridge
    @Binding var fontSize: Double
    @Binding var showComposer: Bool
    @Binding var composerText: String
    var composerFocused: FocusState<Bool>.Binding

    @State private var keyboardVisible = false

    var body: some View {
        VStack(spacing: 0) {
            if showComposer {
                promptComposer
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }

            HStack(spacing: 6) {
                // MARK: Leading pinned anchors (Compose + Esc)
                PulsarGlassGroup(spacing: 6) {
                    HStack(spacing: 6) {
                        Button {
                            PulsarHaptics.selection()
                            withAnimation(.snappy(duration: 0.2)) {
                                showComposer.toggle()
                            }
                            if showComposer {
                                composerFocused.wrappedValue = true
                            } else {
                                composerFocused.wrappedValue = false
                                bridge.showKeyboard()
                            }
                        } label: {
                            Image(systemName: showComposer ? "xmark" : "text.bubble")
                                .font(.caption.weight(.semibold))
                                .frame(width: 22, height: 22)
                        }
                        .pulsarGlassButton(prominent: showComposer)
                        .accessibilityLabel(showComposer ? "Close prompt composer" : "Compose multi-line prompt")

                        AccessoryKeyButton(title: "esc", label: "Escape") {
                            bridge.clearModifiers()
                            bridge.sendBytes([0x1B])
                        }
                    }
                }

                // Subtle separator
                Capsule()
                    .fill(PulsarPalette.muted.opacity(0.28))
                    .frame(width: 1, height: 22)

                // MARK: Center scrollable key rail
                ScrollView(.horizontal, showsIndicators: false) {
                    PulsarGlassGroup(spacing: 6) {
                        HStack(spacing: 6) {
                            // Sticky Ctrl modifier
                            ModifierKeyButton(
                                title: "ctrl",
                                isArmed: bridge.ctrlArmed,
                                label: bridge.ctrlArmed ? "Control armed" : "Control modifier"
                            ) {
                                bridge.toggleCtrl()
                            }

                            // Sticky Alt / Option modifier
                            ModifierKeyButton(
                                title: "⌥",
                                isArmed: bridge.altArmed,
                                label: bridge.altArmed ? "Option armed" : "Option modifier"
                            ) {
                                bridge.toggleAlt()
                            }

                            AccessoryKeyButton(title: "tab", label: "Tab") {
                                bridge.sendKeyWithModifiers([0x09])
                            }

                            AccessoryKeyButton(title: "⇧tab", label: "Shift Tab") {
                                bridge.clearModifiers()
                                bridge.sendBytes([0x1B, 0x5B, 0x5A])
                            }

                            // Insert newline without submitting (Claude Code / Codex / opencode)
                            AccessoryKeyButton(title: "⌥↩", label: "Insert newline") {
                                bridge.clearModifiers()
                                bridge.sendBytes([0x1B, 0x0D])
                            }

                            AccessoryKeyButton(title: "^C", label: "Control C interrupt") {
                                bridge.clearModifiers()
                                bridge.sendBytes([0x03])
                            }

                            AccessoryKeyButton(title: "^D", label: "Control D") {
                                bridge.clearModifiers()
                                bridge.sendBytes([0x04])
                            }

                            AccessoryKeyButton(title: "^L", label: "Control L redraw") {
                                bridge.clearModifiers()
                                bridge.sendBytes([0x0C])
                            }

                            // Hold-to-repeat arrow cluster (respects armed ⌥ for word jump)
                            RepeatableArrowButton(systemImage: "arrow.left", label: "Left arrow") {
                                bridge.sendArrow(.left)
                            }
                            RepeatableArrowButton(systemImage: "arrow.down", label: "Down arrow") {
                                bridge.sendArrow(.down)
                            }
                            RepeatableArrowButton(systemImage: "arrow.up", label: "Up arrow") {
                                bridge.sendArrow(.up)
                            }
                            RepeatableArrowButton(systemImage: "arrow.right", label: "Right arrow") {
                                bridge.sendArrow(.right)
                            }

                            // Function, navigation & tmux scrollback menu
                            fnMenu

                            // Bracketed Paste
                            Button {
                                PulsarHaptics.tap()
                                if let text = UIPasteboard.general.string, !text.isEmpty {
                                    bridge.sendPaste(text)
                                }
                            } label: {
                                Image(systemName: "doc.on.clipboard")
                                    .font(.caption.weight(.semibold))
                                    .frame(minWidth: 20, minHeight: 20)
                            }
                            .pulsarGlassButton()
                            .accessibilityLabel("Paste clipboard")

                            // Text size menu
                            fontSizeMenu
                        }
                        .padding(.vertical, 2)
                    }
                }

                // Subtle separator
                Capsule()
                    .fill(PulsarPalette.muted.opacity(0.28))
                    .frame(width: 1, height: 22)

                // MARK: Trailing pinned keyboard toggle
                Button {
                    PulsarHaptics.tap()
                    if keyboardVisible || showComposer {
                        composerFocused.wrappedValue = false
                        bridge.hideKeyboard()
                    } else {
                        bridge.showKeyboard()
                    }
                } label: {
                    Image(systemName: (keyboardVisible || showComposer) ? "keyboard.chevron.compact.down" : "keyboard")
                        .font(.caption.weight(.semibold))
                        .frame(width: 24, height: 22)
                }
                .pulsarGlassButton()
                .accessibilityLabel((keyboardVisible || showComposer) ? "Hide keyboard" : "Show keyboard")
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 7)
        }
        .background(
            SwiftUI.Color(uiColor: UIColor(hex: PulsarPalette.terminalBackground))
                .overlay(alignment: .top) {
                    Rectangle()
                        .fill(PulsarPalette.muted.opacity(0.18))
                        .frame(height: 0.5)
                }
        )
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in
            withAnimation(.easeOut(duration: 0.18)) {
                keyboardVisible = true
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in
            withAnimation(.easeOut(duration: 0.18)) {
                keyboardVisible = false
            }
        }
    }

    // MARK: - Prompt Composer

    private var promptComposer: some View {
        let trimmed = composerText.trimmingCharacters(in: .whitespacesAndNewlines)
        return PulsarGlassGroup(spacing: 8) {
            HStack(alignment: .bottom, spacing: 8) {
                TextField("Prompt \(sessionName)…", text: $composerText, axis: .vertical)
                    .focused(composerFocused)
                    .lineLimit(1...5)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 9)
                    .pulsarGlass(in: RoundedRectangle(cornerRadius: 20, style: .continuous))

                Button {
                    guard !trimmed.isEmpty else { return }
                    PulsarHaptics.tap()
                    bridge.sendPrompt(trimmed, submit: true)
                    composerText = ""
                    composerFocused.wrappedValue = false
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
                .disabled(trimmed.isEmpty)
                .contextMenu {
                    Button {
                        guard !trimmed.isEmpty else { return }
                        PulsarHaptics.tap()
                        bridge.sendPrompt(trimmed, submit: false)
                        composerText = ""
                        composerFocused.wrappedValue = false
                        withAnimation(.snappy(duration: 0.2)) {
                            showComposer = false
                        }
                    } label: {
                        Label("Paste without Enter", systemImage: "doc.on.clipboard")
                    }
                }
            }
            .padding(.horizontal, 10)
            .padding(.top, 8)
            .padding(.bottom, 2)
        }
    }

    // MARK: - Menus

    private var fnMenu: some View {
        Menu {
            Section("History scroll") {
                fnItem("Scroll history up", seq: "\u{1B}[9001~")
                fnItem("Scroll history down", seq: "\u{1B}[9002~")
                fnItem("Exit history scroll", seq: "\u{1B}[9003~")
            }
            Section("Navigation") {
                fnItem("Home", seq: "\u{1B}[H")
                fnItem("End", seq: "\u{1B}[F")
                fnItem("Page Up", seq: "\u{1B}[5~")
                fnItem("Page Down", seq: "\u{1B}[6~")
            }
            Section("Shortcuts") {
                fnItem("Reverse search (^R)", seq: "\u{12}")
                fnItem("Start of line (^A)", seq: "\u{01}")
                fnItem("End of line (^E)", seq: "\u{05}")
                fnItem("Delete word (^W)", seq: "\u{17}")
                fnItem("Clear line (^U)", seq: "\u{15}")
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
                .frame(minWidth: 22, minHeight: 20)
        }
        .pulsarGlassButton()
        .accessibilityLabel("Function, navigation, and history keys")
    }

    private var fontSizeMenu: some View {
        Menu {
            Button {
                PulsarHaptics.tap()
                fontSize = min(19, fontSize + 1)
            } label: {
                Label("Larger text (\(Int(min(19, fontSize + 1))) pt)", systemImage: "textformat.size.larger")
            }
            .disabled(fontSize >= 19)

            Button {
                PulsarHaptics.tap()
                fontSize = max(10, fontSize - 1)
            } label: {
                Label("Smaller text (\(Int(max(10, fontSize - 1))) pt)", systemImage: "textformat.size.smaller")
            }
            .disabled(fontSize <= 10)

            Divider()

            Button {
                PulsarHaptics.selection()
                fontSize = 13
            } label: {
                Label("Reset to 13 pt", systemImage: "arrow.counterclockwise")
            }
            .disabled(fontSize == 13)
        } label: {
            Text("Aa")
                .font(.pulsarMono(.caption, size: 12).weight(.medium))
                .frame(minWidth: 22, minHeight: 20)
        }
        .pulsarGlassButton()
        .accessibilityLabel("Terminal text size, currently \(Int(fontSize)) points")
    }

    private func fnItem(_ title: String, seq: String) -> some View {
        Button(title) {
            PulsarHaptics.tap()
            bridge.clearModifiers()
            bridge.send(Data(seq.utf8))
        }
    }
}

// MARK: - Key Components

private struct AccessoryKeyButton: View {
    let title: String
    let label: String
    let action: () -> Void

    var body: some View {
        Button {
            PulsarHaptics.tap()
            action()
        } label: {
            Text(title)
                .font(.pulsarMono(.caption, size: 12).weight(.medium))
                .frame(minWidth: 26, minHeight: 20)
        }
        .pulsarGlassButton()
        .accessibilityLabel(label)
    }
}

private struct ModifierKeyButton: View {
    let title: String
    let isArmed: Bool
    let label: String
    let action: () -> Void

    var body: some View {
        Button {
            PulsarHaptics.selection()
            action()
        } label: {
            HStack(spacing: 4) {
                if isArmed {
                    Circle()
                        .fill(PulsarPalette.star)
                        .frame(width: 5, height: 5)
                }
                Text(title)
                    .font(.pulsarMono(.caption, size: 12).weight(.semibold))
            }
            .frame(minWidth: 26, minHeight: 20)
        }
        .pulsarGlassButton(prominent: isArmed)
        .accessibilityLabel(label)
        .accessibilityAddTraits(isArmed ? .isSelected : [])
    }
}

/// Arrow key that disambiguates horizontal ScrollView swipes, fires on quick
/// tap, and repeats smoothly at ~13 Hz when held down.
private struct RepeatableArrowButton: View {
    let systemImage: String
    let label: String
    let action: () -> Void

    @State private var didRepeat = false
    @State private var repeatTask: Task<Void, Never>?

    var body: some View {
        Button {
            if didRepeat {
                didRepeat = false
                return
            }
            PulsarHaptics.tap()
            action()
        } label: {
            Image(systemName: systemImage)
                .font(.caption.weight(.semibold))
                .frame(minWidth: 20, minHeight: 20)
        }
        .buttonStyle(RepeatableKeyButtonStyle { pressing in
            if pressing {
                didRepeat = false
                repeatTask?.cancel()
                repeatTask = Task { @MainActor in
                    try? await Task.sleep(for: .milliseconds(300))
                    guard !Task.isCancelled else { return }
                    didRepeat = true
                    PulsarHaptics.tap()
                    action()
                    while !Task.isCancelled {
                        try? await Task.sleep(for: .milliseconds(75))
                        guard !Task.isCancelled else { break }
                        action()
                    }
                }
            } else {
                repeatTask?.cancel()
                repeatTask = nil
            }
        })
        .onDisappear {
            repeatTask?.cancel()
            repeatTask = nil
        }
        .accessibilityLabel(label)
    }
}

private struct RepeatableKeyButtonStyle: ButtonStyle {
    let onPressingChanged: (Bool) -> Void

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(PulsarPalette.star)
            .padding(.horizontal, 8)
            .padding(.vertical, 6)
            .pulsarGlass(
                in: Capsule(),
                tint: configuration.isPressed ? PulsarPalette.accent.opacity(0.32) : nil,
                interactive: true
            )
            .scaleEffect(configuration.isPressed ? 0.94 : 1.0)
            .animation(.easeOut(duration: 0.1), value: configuration.isPressed)
            .onChange(of: configuration.isPressed) { _, pressing in
                onPressingChanged(pressing)
            }
    }
}
