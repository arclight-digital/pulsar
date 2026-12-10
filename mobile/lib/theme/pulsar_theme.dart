import 'dart:ui';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:xterm/xterm.dart';

/// Pulsar desktop theme palette (`system_files/usr/share/pulsar/themes/pulsar/theme.toml`).
/// Cyan accent on dark, violet accent on light. Never uses colored edge bars
/// to mark state (DESIGN.md): state is shown with fills, text color, dots, or rings.
class PulsarColors {
  final Brightness brightness;
  final Color ink;
  final Color surface;
  final Color card;
  final Color deep;
  final Color star;
  final Color muted;
  final Color accent;
  final Color peri;
  final Color violet;
  final Color green;
  final Color orange;
  final Color red;

  const PulsarColors({
    required this.brightness,
    required this.ink,
    required this.surface,
    required this.card,
    required this.deep,
    required this.star,
    required this.muted,
    required this.accent,
    required this.peri,
    required this.violet,
    required this.green,
    required this.orange,
    required this.red,
  });

  bool get isDark => brightness == Brightness.dark;

  static const dark = PulsarColors(
    brightness: Brightness.dark,
    ink: Color(0xFF0B0E1A),
    surface: Color(0xFF0F1222),
    card: Color(0xFF141830),
    deep: Color(0xFF241F3D),
    star: Color(0xFFE9EDF7),
    muted: Color(0xFF8A90A8),
    accent: Color(0xFF3ECBFF),
    peri: Color(0xFF8FA8FF),
    violet: Color(0xFFB69CFF),
    green: Color(0xFF5EE6A8),
    orange: Color(0xFFFFA26B),
    red: Color(0xFFFF6B8B),
  );

  static const light = PulsarColors(
    brightness: Brightness.light,
    ink: Color(0xFFF1F3FA),
    surface: Color(0xFFE9ECF6),
    card: Color(0xFFFFFFFF),
    deep: Color(0xFFD9DCF5),
    star: Color(0xFF241F3D),
    muted: Color(0xFF6D6887),
    accent: Color(0xFF4B3FD4),
    peri: Color(0xFF3B5BDB),
    violet: Color(0xFF7A3FD4),
    green: Color(0xFF017E4F),
    orange: Color(0xFFB15012),
    red: Color(0xFFC42B52),
  );

  static PulsarColors of(BuildContext context) {
    return Theme.of(context).brightness == Brightness.dark ? dark : light;
  }

  /// Terminal always renders on dark ink with Pulsar's 16 ANSI colors.
  static const terminalBackground = Color(0xFF0B0E1A);
  static const terminalForeground = Color(0xFFE9EDF7);
  static const terminalCaret = Color(0xFF3ECBFF);

  static const terminalTheme = TerminalTheme(
    cursor: Color(0xFF3ECBFF),
    selection: Color(0x80241F3D),
    foreground: Color(0xFFE9EDF7),
    background: Color(0xFF0B0E1A),
    black: Color(0xFF241F3D),
    red: Color(0xFFFF6B8B),
    green: Color(0xFF5EE6A8),
    yellow: Color(0xFFFFD479),
    blue: Color(0xFF8FA8FF),
    magenta: Color(0xFFB69CFF),
    cyan: Color(0xFF3ECBFF),
    white: Color(0xFFE9EDF7),
    brightBlack: Color(0xFF8A90A8),
    brightRed: Color(0xFFFF7D99),
    brightGreen: Color(0xFF71E9B2),
    brightYellow: Color(0xFFFFD989),
    brightBlue: Color(0xFF9CB2FF),
    brightMagenta: Color(0xFFBFA8FF),
    brightCyan: Color(0xFF55D1FF),
    brightWhite: Color(0xFFFFFFFF),
    searchHitBackground: Color(0x668FA8FF),
    searchHitBackgroundCurrent: Color(0xAA3ECBFF),
    searchHitForeground: Color(0xFF0B0E1A),
  );
}

abstract final class PulsarFonts {
  static const display = 'Host Grotesk';
  static const mono = 'JetBrains Mono';

  static TextStyle displayStyle({
    double size = 16,
    FontWeight weight = FontWeight.w600,
    Color? color,
  }) {
    return TextStyle(
      fontFamily: display,
      fontSize: size,
      fontWeight: weight,
      color: color,
    );
  }

  static TextStyle monoStyle({
    double size = 12,
    FontWeight weight = FontWeight.w400,
    Color? color,
    double? height,
  }) {
    return TextStyle(
      fontFamily: mono,
      fontSize: size,
      fontWeight: weight,
      color: color,
      height: height,
    );
  }
}

abstract final class PulsarTheme {
  static ThemeData build(Brightness brightness) {
    final c = brightness == Brightness.dark ? PulsarColors.dark : PulsarColors.light;
    final scheme = ColorScheme(
      brightness: brightness,
      primary: c.accent,
      onPrimary: brightness == Brightness.dark ? c.ink : Colors.white,
      secondary: c.peri,
      onSecondary: brightness == Brightness.dark ? c.ink : Colors.white,
      error: c.red,
      onError: Colors.white,
      surface: c.surface,
      onSurface: c.star,
      outline: c.muted.withValues(alpha: 0.3),
    );

    return ThemeData(
      useMaterial3: true,
      brightness: brightness,
      colorScheme: scheme,
      scaffoldBackgroundColor: c.ink,
      fontFamily: PulsarFonts.display,
      appBarTheme: AppBarTheme(
        backgroundColor: Colors.transparent,
        foregroundColor: c.star,
        elevation: 0,
        scrolledUnderElevation: 0,
        centerTitle: false,
        titleTextStyle: PulsarFonts.displayStyle(
          size: 18,
          weight: FontWeight.w600,
          color: c.star,
        ),
      ),
      snackBarTheme: SnackBarThemeData(
        behavior: SnackBarBehavior.floating,
        backgroundColor: c.card,
        contentTextStyle: TextStyle(color: c.star),
      ),
      dividerTheme: DividerThemeData(
        color: c.muted.withValues(alpha: 0.18),
        thickness: 0.5,
      ),
    );
  }
}

abstract final class PulsarHaptics {
  static void tap() => HapticFeedback.lightImpact();
  static void selection() => HapticFeedback.selectionClick();
  static void heavy() => HapticFeedback.mediumImpact();
}

/// Nebula-inspired radial backdrop that gives translucent glass surfaces depth.
class PulsarBackdrop extends StatelessWidget {
  final Widget child;

  const PulsarBackdrop({super.key, required this.child});

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    return Stack(
      children: [
        Positioned.fill(
          child: DecoratedBox(
            decoration: BoxDecoration(color: c.ink),
          ),
        ),
        Positioned.fill(
          child: DecoratedBox(
            decoration: BoxDecoration(
              gradient: RadialGradient(
                center: const Alignment(-0.55, -0.75),
                radius: 1.15,
                colors: c.isDark
                    ? const [Color(0x6630296A), Color(0x000B0E1A)]
                    : const [Color(0x88DCD8FA), Color(0x00F1F3FA)],
              ),
            ),
          ),
        ),
        Positioned.fill(
          child: DecoratedBox(
            decoration: BoxDecoration(
              gradient: RadialGradient(
                center: const Alignment(0.75, 0.15),
                radius: 1.05,
                colors: c.isDark
                    ? const [Color(0x550E2A40), Color(0x000B0E1A)]
                    : const [Color(0x88E2F2FB), Color(0x00F1F3FA)],
              ),
            ),
          ),
        ),
        child,
      ],
    );
  }
}

/// Translucent frosted glass surface matching Pulsar's visual language on both
/// iOS and Android (subtle fill + blur + hairline rim, never an edge stripe).
class PulsarGlass extends StatelessWidget {
  final Widget child;
  final double borderRadius;
  final Color? tint;
  final Color? borderColor;
  final EdgeInsetsGeometry? padding;

  const PulsarGlass({
    super.key,
    required this.child,
    this.borderRadius = 18,
    this.tint,
    this.borderColor,
    this.padding,
  });

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    final fill = tint ?? c.card.withValues(alpha: c.isDark ? 0.62 : 0.78);
    final rim = borderColor ??
        (c.isDark
            ? Colors.white.withValues(alpha: 0.10)
            : c.star.withValues(alpha: 0.08));

    return ClipRRect(
      borderRadius: BorderRadius.circular(borderRadius),
      child: BackdropFilter(
        filter: ImageFilter.blur(sigmaX: 14, sigmaY: 14),
        child: Container(
          padding: padding,
          decoration: BoxDecoration(
            color: fill,
            borderRadius: BorderRadius.circular(borderRadius),
            border: Border.all(color: rim, width: 1),
          ),
          child: child,
        ),
      ),
    );
  }
}

/// Floating confirmation toast pill at top of screen.
class PulsarToastBanner extends StatelessWidget {
  final String text;

  const PulsarToastBanner({super.key, required this.text});

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    return SafeArea(
      bottom: false,
      child: Align(
        alignment: Alignment.topCenter,
        child: Padding(
          padding: const EdgeInsets.only(top: 10),
          child: PulsarGlass(
            borderRadius: 999,
            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 10),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                Icon(Icons.check_circle, size: 16, color: c.green),
                const SizedBox(width: 8),
                Text(
                  text,
                  style: TextStyle(
                    fontSize: 13,
                    fontWeight: FontWeight.w600,
                    color: c.star,
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
