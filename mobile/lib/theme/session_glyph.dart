import 'dart:convert';
import 'dart:math' as math;
import 'package:crypto/crypto.dart';
import 'package:material_ui/material_ui.dart';
import '../models/pulsar_models.dart';
import 'pulsar_theme.dart';

// MARK: - Deterministic Session Avatar (exact port of `pulsar-gui::session_icon`)

enum GlyphOutline { circle, squircle, hexagon, diamond }

enum GlyphInside {
  dot,
  ring,
  half,
  quarter,
  orbit,
  grid;

  int get turns {
    switch (this) {
      case GlyphInside.half:
      case GlyphInside.quarter:
        return 4;
      case GlyphInside.orbit:
        return 8;
      default:
        return 1;
    }
  }
}

class SessionGlyphSpec {
  final GlyphOutline outline;
  final GlyphInside inside;
  final int turn;
  final int hue;
  final int hue2;

  const SessionGlyphSpec({
    required this.outline,
    required this.inside,
    required this.turn,
    required this.hue,
    required this.hue2,
  });

  static final List<(GlyphOutline, GlyphInside)> pairs = () {
    final out = <(GlyphOutline, GlyphInside)>[];
    for (final o in GlyphOutline.values) {
      for (final i in GlyphInside.values) {
        if (!(o == GlyphOutline.circle &&
            (i == GlyphInside.dot || i == GlyphInside.ring))) {
          out.add((o, i));
        }
      }
    }
    return out;
  }();

  /// Deterministic spec identical to Rust's `pulsar_gui::session_icon`.
  static SessionGlyphSpec fromSeed(String seed) {
    final h = sha256.convert(utf8.encode(seed)).bytes;
    final pairIdx = ((h[0] << 8) | h[1]) % pairs.length;
    final (outline, inside) = pairs[pairIdx];
    final turn = h[2] % inside.turns;
    final hue = ((h[3] << 8) | h[4]) % 360;
    final hue2 = (hue + 60 + (h[5] % 91)) % 360;
    return SessionGlyphSpec(
      outline: outline,
      inside: inside,
      turn: turn,
      hue: hue,
      hue2: hue2,
    );
  }
}

/// Renders the exact same geometric session avatar as desktop Pulsar Agents
/// and iOS SwiftUI, with an accent ring when waiting (never an edge bar).
class SessionGlyph extends StatelessWidget {
  final String seed;
  final SessionState state;
  final double size;

  const SessionGlyph({
    super.key,
    required this.seed,
    this.state = SessionState.running,
    this.size = 38,
  });

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    final isWaiting = state == SessionState.waiting;
    final isEnded = state == SessionState.ended;
    final spec = SessionGlyphSpec.fromSeed(seed);
    final radius = size * 0.28;

    return SizedBox(
      width: size + 6,
      height: size + 6,
      child: Stack(
        alignment: Alignment.center,
        children: [
          Opacity(
            opacity: isEnded ? 0.55 : 1.0,
            child: ClipRRect(
              borderRadius: BorderRadius.circular(radius),
              child: CustomPaint(
                size: Size.square(size),
                painter: _SessionGlyphPainter(spec: spec, isDark: c.isDark),
              ),
            ),
          ),
          if (isWaiting)
            Container(
              width: size + 5,
              height: size + 5,
              decoration: BoxDecoration(
                borderRadius: BorderRadius.circular(radius + 2.5),
                border: Border.all(color: c.accent, width: 2),
              ),
            ),
        ],
      ),
    );
  }
}

class _SessionGlyphPainter extends CustomPainter {
  final SessionGlyphSpec spec;
  final bool isDark;

  const _SessionGlyphPainter({required this.spec, required this.isDark});

  @override
  void paint(Canvas canvas, Size size) {
    final w = size.width;
    final h = size.height;
    final tileColor = _hsl(spec.hue.toDouble(), 0.32, isDark ? 0.26 : 0.86);
    final glyphColor = _hsl(spec.hue.toDouble(), 0.55, isDark ? 0.74 : 0.36);

    canvas.drawRRect(
      RRect.fromRectAndRadius(
        Offset.zero & size,
        Radius.circular(w * 0.28),
      ),
      Paint()..color = tileColor,
    );

    final cx = w / 2;
    final cy = h / 2;
    final bigR = math.min(w, h) * 0.27;
    final strokeWidth = math.max(w * 0.045, 1.2);

    final strokePaint = Paint()
      ..color = glyphColor
      ..style = PaintingStyle.stroke
      ..strokeWidth = strokeWidth
      ..strokeJoin = StrokeJoin.round;

    final fillPaint = Paint()
      ..color = glyphColor
      ..style = PaintingStyle.fill;

    final outlinePath = Path();
    switch (spec.outline) {
      case GlyphOutline.circle:
        outlinePath.addOval(
          Rect.fromCircle(center: Offset(cx, cy), radius: bigR),
        );
      case GlyphOutline.squircle:
        final q = bigR * 0.92;
        final rr = bigR * 0.45;
        outlinePath.addRRect(
          RRect.fromRectAndRadius(
            Rect.fromLTRB(cx - q, cy - q, cx + q, cy + q),
            Radius.circular(rr),
          ),
        );
      case GlyphOutline.hexagon:
        for (var k = 0; k < 6; k++) {
          final a = (60.0 * k - 90.0) * math.pi / 180.0;
          final x = cx + bigR * math.cos(a);
          final y = cy + bigR * math.sin(a);
          if (k == 0) {
            outlinePath.moveTo(x, y);
          } else {
            outlinePath.lineTo(x, y);
          }
        }
        outlinePath.close();
      case GlyphOutline.diamond:
        final d = bigR * 1.1;
        outlinePath
          ..moveTo(cx, cy - d)
          ..lineTo(cx + d, cy)
          ..lineTo(cx, cy + d)
          ..lineTo(cx - d, cy)
          ..close();
    }
    canvas.drawPath(outlinePath, strokePaint);

    final r = bigR * 0.5;
    switch (spec.inside) {
      case GlyphInside.dot:
        canvas.drawCircle(Offset(cx, cy), bigR * 0.3, fillPaint);
      case GlyphInside.ring:
        canvas.drawCircle(
          Offset(cx, cy),
          bigR * 0.38,
          Paint()
            ..color = glyphColor
            ..style = PaintingStyle.stroke
            ..strokeWidth = math.max(bigR * 0.14, 1.0),
        );
      case GlyphInside.half:
        final start = 90.0 * spec.turn * math.pi / 180.0;
        final p = Path()
          ..addArc(
            Rect.fromCircle(center: Offset(cx, cy), radius: r),
            start,
            math.pi,
          )
          ..close();
        canvas.drawPath(p, fillPaint);
      case GlyphInside.quarter:
        final start = 90.0 * spec.turn * math.pi / 180.0;
        final p = Path()
          ..moveTo(cx, cy)
          ..arcTo(
            Rect.fromCircle(center: Offset(cx, cy), radius: r * 1.1),
            start,
            math.pi / 2,
            false,
          )
          ..close();
        canvas.drawPath(p, fillPaint);
      case GlyphInside.orbit:
        final a = (45.0 * spec.turn - 90.0) * math.pi / 180.0;
        canvas.drawCircle(
          Offset(cx + r * math.cos(a), cy + r * math.sin(a)),
          bigR * 0.2,
          fillPaint,
        );
      case GlyphInside.grid:
        final q = bigR * 0.3;
        final gap = bigR * 0.16;
        for (final x in [cx - gap / 2 - q, cx + gap / 2]) {
          for (final y in [cy - gap / 2 - q, cy + gap / 2]) {
            canvas.drawRect(Rect.fromLTWH(x, y, q, q), fillPaint);
          }
        }
    }
  }

  static Color _hsl(double h, double s, double l) {
    return HSLColor.fromAHSL(1.0, h % 360.0, s, l).toColor();
  }

  @override
  bool shouldRepaint(covariant _SessionGlyphPainter oldDelegate) =>
      oldDelegate.spec.outline != spec.outline ||
      oldDelegate.spec.inside != spec.inside ||
      oldDelegate.spec.turn != spec.turn ||
      oldDelegate.spec.hue != spec.hue ||
      oldDelegate.isDark != isDark;
}

// MARK: - Context Window Meter

class ContextMeterBar extends StatelessWidget {
  final double percent;
  final double width;

  const ContextMeterBar({super.key, required this.percent, this.width = 34});

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    final fillColor = percent >= 90
        ? c.red
        : percent >= 75
            ? c.orange
            : c.peri;
    final frac = (percent.clamp(0.0, 100.0)) / 100.0;

    return Semantics(
      label: 'Context ${percent.round()} percent',
      child: Container(
        width: width,
        height: 4,
        decoration: BoxDecoration(
          color: c.muted.withValues(alpha: 0.24),
          borderRadius: BorderRadius.circular(999),
        ),
        alignment: Alignment.centerLeft,
        child: FractionallySizedBox(
          widthFactor: math.max(0.1, frac),
          child: Container(
            decoration: BoxDecoration(
              color: fillColor,
              borderRadius: BorderRadius.circular(999),
            ),
          ),
        ),
      ),
    );
  }
}

// MARK: - Pulsar Focus Brackets (four corner brackets for QR scanner)

class FocusBracketsFrame extends StatelessWidget {
  final double size;
  final double cornerLength;
  final double strokeWidth;

  const FocusBracketsFrame({
    super.key,
    this.size = 240,
    this.cornerLength = 28,
    this.strokeWidth = 3.5,
  });

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    return IgnorePointer(
      child: CustomPaint(
        size: Size.square(size),
        painter: _FocusBracketsPainter(
          color: c.accent,
          cornerLength: cornerLength,
          strokeWidth: strokeWidth,
        ),
      ),
    );
  }
}

class _FocusBracketsPainter extends CustomPainter {
  final Color color;
  final double cornerLength;
  final double strokeWidth;

  const _FocusBracketsPainter({
    required this.color,
    required this.cornerLength,
    required this.strokeWidth,
  });

  @override
  void paint(Canvas canvas, Size size) {
    final w = size.width;
    final h = size.height;
    final c = cornerLength;
    const r = 10.0;

    final path = Path()
      // Top-left
      ..moveTo(0, c)
      ..lineTo(0, r)
      ..quadraticBezierTo(0, 0, r, 0)
      ..lineTo(c, 0)
      // Top-right
      ..moveTo(w - c, 0)
      ..lineTo(w - r, 0)
      ..quadraticBezierTo(w, 0, w, r)
      ..lineTo(w, c)
      // Bottom-right
      ..moveTo(w, h - c)
      ..lineTo(w, h - r)
      ..quadraticBezierTo(w, h, w - r, h)
      ..lineTo(w - c, h)
      // Bottom-left
      ..moveTo(c, h)
      ..lineTo(r, h)
      ..quadraticBezierTo(0, h, 0, h - r)
      ..lineTo(0, h - c);

    // Subtle glow
    canvas.drawPath(
      path,
      Paint()
        ..color = color.withValues(alpha: 0.35)
        ..style = PaintingStyle.stroke
        ..strokeWidth = strokeWidth + 4
        ..strokeCap = StrokeCap.round
        ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 6),
    );

    canvas.drawPath(
      path,
      Paint()
        ..color = color
        ..style = PaintingStyle.stroke
        ..strokeWidth = strokeWidth
        ..strokeCap = StrokeCap.round
        ..strokeJoin = StrokeJoin.round,
    );
  }

  @override
  bool shouldRepaint(covariant _FocusBracketsPainter oldDelegate) =>
      oldDelegate.color != color;
}
