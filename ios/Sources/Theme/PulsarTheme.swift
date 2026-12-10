import CoreText
import SwiftUI
import UIKit

// MARK: - Palette

/// The Pulsar desktop theme's palette (system_files/usr/share/pulsar/themes/pulsar/theme.toml),
/// light and dark. Cyan is the accent on dark, violet on light, as on the desktop.
enum PulsarPalette {
    static let ink = adaptive(dark: 0x0B0E1A, light: 0xF1F3FA)
    static let surface = adaptive(dark: 0x0F1222, light: 0xE9ECF6)
    static let card = adaptive(dark: 0x141830, light: 0xFFFFFF)
    static let deep = adaptive(dark: 0x241F3D, light: 0xD9DCF5)
    static let star = adaptive(dark: 0xE9EDF7, light: 0x241F3D)
    static let muted = adaptive(dark: 0x8A90A8, light: 0x6D6887)

    static let accent = adaptive(dark: 0x3ECBFF, light: 0x4B3FD4)
    static let peri = adaptive(dark: 0x8FA8FF, light: 0x3B5BDB)
    static let violet = adaptive(dark: 0xB69CFF, light: 0x7A3FD4)
    static let green = adaptive(dark: 0x5EE6A8, light: 0x017E4F)
    static let orange = adaptive(dark: 0xFFA26B, light: 0xB15012)
    static let red = adaptive(dark: 0xFF6B8B, light: 0xC42B52)

    static func adaptive(dark: UInt32, light: UInt32) -> Color {
        Color(uiColor: UIColor { traits in
            UIColor(hex: traits.userInterfaceStyle == .dark ? dark : light)
        })
    }

    /// The terminal stays on ink in both appearances; these are the dark
    /// variant's 16 ANSI slots as `pulsar-theme` derives them.
    static let terminalANSI: [UInt32] = [
        0x241F3D, 0xFF6B8B, 0x5EE6A8, 0xFFD479, 0x8FA8FF, 0xB69CFF, 0x3ECBFF, 0xE9EDF7,
        0x8A90A8, 0xFF7D99, 0x71E9B2, 0xFFD989, 0x9CB2FF, 0xBFA8FF, 0x55D1FF, 0xFFFFFF,
    ]
    static let terminalBackground: UInt32 = 0x0B0E1A
    static let terminalForeground: UInt32 = 0xE9EDF7
    static let terminalCaret: UInt32 = 0x3ECBFF
    static let terminalSelection: UInt32 = 0x241F3D
}

extension UIColor {
    convenience init(hex: UInt32, alpha: CGFloat = 1) {
        self.init(
            red: CGFloat((hex >> 16) & 0xFF) / 255,
            green: CGFloat((hex >> 8) & 0xFF) / 255,
            blue: CGFloat(hex & 0xFF) / 255,
            alpha: alpha
        )
    }
}

extension PulsarSession.SessionState {
    var tint: Color {
        switch self {
        case .running: return PulsarPalette.green
        case .waiting: return PulsarPalette.accent
        case .ended: return PulsarPalette.muted
        }
    }

    var label: String {
        switch self {
        case .running: return "Running"
        case .waiting: return "Waiting for you"
        case .ended: return "Stopped"
        }
    }
}

// MARK: - Haptics

enum PulsarHaptics {
    static func tap() {
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
    }

    static func selection() {
        UISelectionFeedbackGenerator().selectionChanged()
    }

    static func success() {
        UINotificationFeedbackGenerator().notificationOccurred(.success)
    }

    static func warning() {
        UINotificationFeedbackGenerator().notificationOccurred(.warning)
    }
}

// MARK: - Fonts

/// Host Grotesk and JetBrains Mono, the brand's typefaces (assets/fonts),
/// registered from the bundle at launch.
enum PulsarFonts {
    static let mono = "JetBrains Mono"
    static let display = "Host Grotesk"

    static func register() {
        for name in ["JetBrainsMono-VariableFont_wght", "HostGrotesk-VariableFont_wght"] {
            guard let url = Bundle.main.url(forResource: name, withExtension: "ttf") else { continue }
            CTFontManagerRegisterFontsForURL(url as CFURL, .process, nil)
        }
    }

    static func uiMono(size: CGFloat) -> UIFont {
        let descriptor = UIFontDescriptor(fontAttributes: [.family: mono])
        let font = UIFont(descriptor: descriptor, size: size)
        return font.familyName == mono ? font : .monospacedSystemFont(ofSize: size, weight: .regular)
    }
}

extension Font {
    static func pulsarMono(_ style: Font.TextStyle, size: CGFloat) -> Font {
        .custom(PulsarFonts.mono, size: size, relativeTo: style)
    }

    static func pulsarDisplay(_ style: Font.TextStyle, size: CGFloat) -> Font {
        .custom(PulsarFonts.display, size: size, relativeTo: style)
    }
}

// MARK: - Backdrop

/// The ground every screen sits on: ink with a violet and a cyan bloom, after
/// the Nebula wallpaper. Glass needs something behind it to refract.
struct PulsarBackdrop: View {
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        Group {
            if #available(iOS 18.0, *) {
                MeshGradient(
                    width: 3,
                    height: 3,
                    points: [
                        [0, 0], [0.5, 0], [1, 0],
                        [0, 0.5], [0.62, 0.42], [1, 0.5],
                        [0, 1], [0.5, 1], [1, 1],
                    ],
                    colors: meshColors
                )
            } else {
                LinearGradient(colors: [meshColors[1], meshColors[7]], startPoint: .top, endPoint: .bottom)
            }
        }
        .ignoresSafeArea()
    }

    private var meshColors: [SwiftUI.Color] {
        func c(_ hex: UInt32) -> SwiftUI.Color { SwiftUI.Color(uiColor: UIColor(hex: hex)) }
        if scheme == .dark {
            return [
                c(0x1C1838), c(0x2A2446), c(0x0F1222),
                c(0x0B0E1A), c(0x30296A), c(0x0E2A40),
                c(0x070912), c(0x0B0E1A), c(0x0F1222),
            ]
        }
        return [
            c(0xE9E6FB), c(0xF1F3FA), c(0xE2F2FB),
            c(0xF1F3FA), c(0xDCD8FA), c(0xE4F4FC),
            c(0xF1F3FA), c(0xEEF0FA), c(0xE9ECF6),
        ]
    }
}

// MARK: - Glass & Shared Surfaces

extension View {
    /// Liquid Glass on iOS 26 and later; a thin material before it.
    @ViewBuilder
    func pulsarGlass<S: Shape>(in shape: S, tint: SwiftUI.Color? = nil, interactive: Bool = false) -> some View {
        if #available(iOS 26.0, *) {
            self.glassEffect(Glass.regular.tint(tint).interactive(interactive), in: shape)
        } else {
            self.background(.ultraThinMaterial, in: shape)
                .background((tint ?? .clear).opacity(0.25), in: shape)
        }
    }

    /// The glass button style on iOS 26 and later; bordered before it.
    @ViewBuilder
    func pulsarGlassButton(prominent: Bool = false) -> some View {
        if #available(iOS 26.0, *) {
            if prominent {
                self.buttonStyle(.glassProminent)
            } else {
                self.buttonStyle(.glass)
            }
        } else {
            if prominent {
                self.buttonStyle(.borderedProminent)
            } else {
                self.buttonStyle(.bordered)
            }
        }
    }

    /// Lists and forms drawn over the backdrop instead of their own ground.
    func pulsarListGround() -> some View {
        self.scrollContentBackground(.hidden)
            .background(PulsarBackdrop())
    }
}

/// Groups glass shapes so they blend into each other on iOS 26 and later.
struct PulsarGlassGroup<Content: View>: View {
    var spacing: CGFloat = 8
    @ViewBuilder var content: Content

    var body: some View {
        if #available(iOS 26.0, *) {
            GlassEffectContainer(spacing: spacing) { content }
        } else {
            content
        }
    }
}

/// Subtle floating confirmation pill (auto-dismissed by caller).
struct PulsarToastBanner: View {
    let text: String
    var icon: String = "checkmark.circle.fill"
    var tint: Color = PulsarPalette.green

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: icon)
                .foregroundStyle(tint)
            Text(text)
                .font(.subheadline.weight(.medium))
                .foregroundStyle(PulsarPalette.star)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .pulsarGlass(in: Capsule())
        .shadow(color: .black.opacity(0.25), radius: 12, y: 4)
        .transition(.move(edge: .top).combined(with: .opacity))
    }
}
