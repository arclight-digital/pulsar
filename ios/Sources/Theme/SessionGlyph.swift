import CryptoKit
import SwiftUI

// MARK: - Deterministic Session Avatar (exact port of `pulsar-gui::session_icon`)

/// Draws the exact same geometric session avatar as the Pulsar desktop Agents
/// app: SHA-256 of the session's icon seed selects one of 22 curated
/// outline/inside pairs, a rotation step, and a tile hue. When a session is
/// waiting on you, an accent ring frames the tile (never an edge bar; DESIGN.md).
struct SessionGlyph: View {
    let seed: String
    var state: PulsarSession.SessionState = .running
    var size: CGFloat = 38

    @Environment(\.colorScheme) private var scheme

    private enum Outline: CaseIterable {
        case circle, squircle, hexagon, diamond
    }

    private enum Inside: CaseIterable {
        case dot, ring, half, quarter, orbit, grid

        var turns: UInt32 {
            switch self {
            case .half, .quarter: return 4
            case .orbit: return 8
            default: return 1
            }
        }
    }

    private struct Spec {
        let outline: Outline
        let inside: Inside
        let turn: UInt32
        let hue: Double
    }

    private static let pairs: [(Outline, Inside)] = {
        var out: [(Outline, Inside)] = []
        for o in Outline.allCases {
            for i in Inside.allCases {
                if !(o == .circle && (i == .dot || i == .ring)) {
                    out.append((o, i))
                }
            }
        }
        return out
    }()

    private var spec: Spec {
        let hash = Array(SHA256.hash(data: Data(seed.utf8)))
        let pairIndex = (Int(hash[0]) << 8 | Int(hash[1])) % Self.pairs.count
        let (outline, inside) = Self.pairs[pairIndex]
        let turn = UInt32(hash[2]) % inside.turns
        let hue = Double((Int(hash[3]) << 8 | Int(hash[4])) % 360)
        return Spec(outline: outline, inside: inside, turn: turn, hue: hue)
    }

    var body: some View {
        let isWaiting = state == .waiting
        let isEnded = state == .ended
        let cornerRadius = size * 0.28

        ZStack {
            Canvas { ctx, canvasSize in
                drawGlyph(ctx: &ctx, size: canvasSize)
            }
            .frame(width: size, height: size)
            .clipShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
            .opacity(isEnded ? 0.55 : 1.0)

            if isWaiting {
                RoundedRectangle(cornerRadius: cornerRadius + 2.5, style: .continuous)
                    .strokeBorder(PulsarPalette.accent, lineWidth: 2)
                    .frame(width: size + 5, height: size + 5)
            }
        }
        .frame(width: size + 5, height: size + 5)
        .accessibilityHidden(true)
    }

    private func drawGlyph(ctx: inout GraphicsContext, size: CGSize) {
        let w = size.width
        let h = size.height
        let s = spec
        let isDark = scheme == .dark

        let tileColor = hslColor(h: s.hue, s: 0.32, l: isDark ? 0.26 : 0.86)
        let glyphColor = hslColor(h: s.hue, s: 0.55, l: isDark ? 0.74 : 0.36)

        ctx.fill(
            Path(roundedRect: CGRect(origin: .zero, size: size), cornerRadius: w * 0.28),
            with: .color(tileColor)
        )

        let cx = w / 2
        let cy = h / 2
        let bigR = min(w, h) * 0.27
        let lineWidth = max(w * 0.045, 1.2)

        var outlinePath = Path()
        switch s.outline {
        case .circle:
            outlinePath.addEllipse(in: CGRect(x: cx - bigR, y: cy - bigR, width: bigR * 2, height: bigR * 2))
        case .squircle:
            let q = bigR * 0.92
            let rr = bigR * 0.45
            outlinePath.addRoundedRect(
                in: CGRect(x: cx - q, y: cy - q, width: q * 2, height: q * 2),
                cornerSize: CGSize(width: rr, height: rr)
            )
        case .hexagon:
            for k in 0..<6 {
                let a = (60.0 * Double(k) - 90.0) * .pi / 180.0
                let pt = CGPoint(x: cx + bigR * cos(a), y: cy + bigR * sin(a))
                if k == 0 { outlinePath.move(to: pt) } else { outlinePath.addLine(to: pt) }
            }
            outlinePath.closeSubpath()
        case .diamond:
            let d = bigR * 1.1
            outlinePath.move(to: CGPoint(x: cx, y: cy - d))
            outlinePath.addLine(to: CGPoint(x: cx + d, y: cy))
            outlinePath.addLine(to: CGPoint(x: cx, y: cy + d))
            outlinePath.addLine(to: CGPoint(x: cx - d, y: cy))
            outlinePath.closeSubpath()
        }
        ctx.stroke(outlinePath, with: .color(glyphColor), style: StrokeStyle(lineWidth: lineWidth, lineJoin: .round))

        let r = bigR * 0.5
        switch s.inside {
        case .dot:
            let dr = bigR * 0.3
            ctx.fill(
                Path(ellipseIn: CGRect(x: cx - dr, y: cy - dr, width: dr * 2, height: dr * 2)),
                with: .color(glyphColor)
            )
        case .ring:
            let rr = bigR * 0.38
            ctx.stroke(
                Path(ellipseIn: CGRect(x: cx - rr, y: cy - rr, width: rr * 2, height: rr * 2)),
                with: .color(glyphColor),
                lineWidth: max(bigR * 0.14, 1.0)
            )
        case .half:
            let start = Angle(degrees: 90.0 * Double(s.turn))
            var p = Path()
            p.addArc(center: CGPoint(x: cx, y: cy), radius: r, startAngle: start, endAngle: start + .degrees(180), clockwise: false)
            p.closeSubpath()
            ctx.fill(p, with: .color(glyphColor))
        case .quarter:
            let start = Angle(degrees: 90.0 * Double(s.turn))
            var p = Path()
            p.move(to: CGPoint(x: cx, y: cy))
            p.addArc(center: CGPoint(x: cx, y: cy), radius: r * 1.1, startAngle: start, endAngle: start + .degrees(90), clockwise: false)
            p.closeSubpath()
            ctx.fill(p, with: .color(glyphColor))
        case .orbit:
            let a = (45.0 * Double(s.turn) - 90.0) * .pi / 180.0
            let mr = bigR * 0.2
            let mx = cx + r * cos(a)
            let my = cy + r * sin(a)
            ctx.fill(
                Path(ellipseIn: CGRect(x: mx - mr, y: my - mr, width: mr * 2, height: mr * 2)),
                with: .color(glyphColor)
            )
        case .grid:
            let q = bigR * 0.3
            let gap = bigR * 0.16
            var p = Path()
            for x in [cx - gap / 2 - q, cx + gap / 2] {
                for y in [cy - gap / 2 - q, cy + gap / 2] {
                    p.addRect(CGRect(x: x, y: y, width: q, height: q))
                }
            }
            ctx.fill(p, with: .color(glyphColor))
        }
    }

    private func hslColor(h: Double, s: Double, l: Double) -> Color {
        let hNorm = h / 360.0
        if s == 0 { return Color(red: l, green: l, blue: l) }
        let m2 = l <= 0.5 ? l * (1 + s) : l + s - l * s
        let m1 = 2 * l - m2
        func channel(_ hue: Double) -> Double {
            var x = hue.truncatingRemainder(dividingBy: 1.0)
            if x < 0 { x += 1.0 }
            if x < 1.0 / 6.0 { return m1 + (m2 - m1) * x * 6.0 }
            if x < 0.5 { return m2 }
            if x < 2.0 / 3.0 { return m1 + (m2 - m1) * (2.0 / 3.0 - x) * 6.0 }
            return m1
        }
        return Color(red: channel(hNorm + 1.0 / 3.0), green: channel(hNorm), blue: channel(hNorm - 1.0 / 3.0))
    }
}

// MARK: - Context Window Meter (matches desktop `meter_bar`)

struct ContextMeterBar: View {
    let percent: Double
    var width: CGFloat = 34

    private var fillColor: Color {
        if percent >= 90 { return PulsarPalette.red }
        if percent >= 75 { return PulsarPalette.orange }
        return PulsarPalette.peri
    }

    var body: some View {
        GeometryReader { geo in
            ZStack(alignment: .leading) {
                Capsule()
                    .fill(PulsarPalette.muted.opacity(0.22))
                Capsule()
                    .fill(fillColor)
                    .frame(width: max(3, geo.size.width * CGFloat(min(max(percent, 0), 100) / 100.0)))
            }
        }
        .frame(width: width, height: 4)
        .accessibilityLabel("Context \(Int(percent)) percent")
    }
}

// MARK: - Pulsar Focus Brackets (four corner brackets for QR viewfinder)

struct FocusBracketsFrame: View {
    var size: CGFloat = 240
    var cornerLength: CGFloat = 28
    var lineWidth: CGFloat = 3.5
    var color: Color = PulsarPalette.accent

    var body: some View {
        Canvas { ctx, s in
            let w = s.width
            let h = s.height
            let c = cornerLength
            let r: CGFloat = 10
            var path = Path()

            // Top-left
            path.move(to: CGPoint(x: 0, y: c))
            path.addLine(to: CGPoint(x: 0, y: r))
            path.addQuadCurve(to: CGPoint(x: r, y: 0), control: .zero)
            path.addLine(to: CGPoint(x: c, y: 0))

            // Top-right
            path.move(to: CGPoint(x: w - c, y: 0))
            path.addLine(to: CGPoint(x: w - r, y: 0))
            path.addQuadCurve(to: CGPoint(x: w, y: r), control: CGPoint(x: w, y: 0))
            path.addLine(to: CGPoint(x: w, y: c))

            // Bottom-right
            path.move(to: CGPoint(x: w, y: h - c))
            path.addLine(to: CGPoint(x: w, y: h - r))
            path.addQuadCurve(to: CGPoint(x: w - r, y: h), control: CGPoint(x: w, y: h))
            path.addLine(to: CGPoint(x: w - c, y: h))

            // Bottom-left
            path.move(to: CGPoint(x: c, y: h))
            path.addLine(to: CGPoint(x: r, y: h))
            path.addQuadCurve(to: CGPoint(x: 0, y: h - r), control: CGPoint(x: 0, y: h))
            path.addLine(to: CGPoint(x: 0, y: h - c))

            ctx.stroke(
                path,
                with: .color(color),
                style: StrokeStyle(lineWidth: lineWidth, lineCap: .round, lineJoin: .round)
            )
        }
        .frame(width: size, height: size)
        .shadow(color: color.opacity(0.45), radius: 8)
        .accessibilityHidden(true)
    }
}
