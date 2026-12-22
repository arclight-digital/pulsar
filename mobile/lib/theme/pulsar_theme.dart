import 'dart:ui';
import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:xterm/xterm.dart';

/// Pulsar desktop theme palette (`system_files/usr/share/pulsar/themes/pulsar/theme.toml`),
/// tuned so every text/surface pair passes WCAG AA (>= 4.5:1) in both Dark and
/// Light mode. Never marks state with a colored edge bar (DESIGN.md): state is
/// shown with fills, text color, dots, or rings.
class PulsarColors {
  final Brightness brightness;
  final Color ink;
  final Color surface;
  final Color card;
  final Color elevated;
  final Color deep;
  final Color border;
  final Color star;
  final Color dim;
  final Color muted;
  final Color accent;
  final Color onAccent;
  final Color accentSoft;
  final Color peri;
  final Color violet;
  final Color green;
  final Color greenSoft;
  final Color orange;
  final Color orangeSoft;
  final Color red;
  final Color redSoft;

  const PulsarColors({
    required this.brightness,
    required this.ink,
    required this.surface,
    required this.card,
    required this.elevated,
    required this.deep,
    required this.border,
    required this.star,
    required this.dim,
    required this.muted,
    required this.accent,
    required this.onAccent,
    required this.accentSoft,
    required this.peri,
    required this.violet,
    required this.green,
    required this.greenSoft,
    required this.orange,
    required this.orangeSoft,
    required this.red,
    required this.redSoft,
  });

  bool get isDark => brightness == Brightness.dark;

  static const dark = PulsarColors(
    brightness: Brightness.dark,
    ink: Color(0xFF0B0E1A),
    surface: Color(0xFF0F1222),
    card: Color(0xFF151932),
    elevated: Color(0xFF1C2140),
    deep: Color(0xFF241F3D),
    border: Color(0xFF2E3459),
    star: Color(0xFFEDF1FA),
    dim: Color(0xFFB9BFD3),
    muted: Color(0xFF949AB3),
    accent: Color(0xFF3ECBFF),
    onAccent: Color(0xFF08101C),
    accentSoft: Color(0xFF16324A),
    peri: Color(0xFF97AEFF),
    violet: Color(0xFFC0A8FF),
    green: Color(0xFF5EE6A8),
    greenSoft: Color(0xFF132E2B),
    orange: Color(0xFFFFA873),
    orangeSoft: Color(0xFF36221D),
    red: Color(0xFFFF7594),
    redSoft: Color(0xFF381A2A),
  );

  static const light = PulsarColors(
    brightness: Brightness.light,
    ink: Color(0xFFF0F2FA),
    surface: Color(0xFFE6E9F5),
    card: Color(0xFFFFFFFF),
    elevated: Color(0xFFFFFFFF),
    deep: Color(0xFFD9DEF2),
    border: Color(0xFFC7CDE5),
    star: Color(0xFF1D1933),
    dim: Color(0xFF423D5C),
    muted: Color(0xFF5D5878),
    accent: Color(0xFF4639C9),
    onAccent: Color(0xFFFFFFFF),
    accentSoft: Color(0xFFE5E3FB),
    peri: Color(0xFF314EC9),
    violet: Color(0xFF6B32C4),
    green: Color(0xFF016E45),
    greenSoft: Color(0xFFDDF4EA),
    orange: Color(0xFF9E440C),
    orangeSoft: Color(0xFFFBE9DD),
    red: Color(0xFFB32046),
    redSoft: Color(0xFFFCE2E9),
  );

  static PulsarColors of(BuildContext context) {
    return Theme.of(context).brightness == Brightness.dark ? dark : light;
  }

  /// Terminal always renders on dark ink with Pulsar's 16 ANSI colors.
  static const terminalBackground = Color(0xFF0B0E1A);
  static const terminalForeground = Color(0xFFEDF1FA);
  static const terminalCaret = Color(0xFF3ECBFF);

  static const terminalTheme = TerminalTheme(
    cursor: Color(0xFF3ECBFF),
    selection: Color(0x88241F3D),
    foreground: Color(0xFFEDF1FA),
    background: Color(0xFF0B0E1A),
    black: Color(0xFF241F3D),
    red: Color(0xFFFF6B8B),
    green: Color(0xFF5EE6A8),
    yellow: Color(0xFFFFD479),
    blue: Color(0xFF8FA8FF),
    magenta: Color(0xFFB69CFF),
    cyan: Color(0xFF3ECBFF),
    white: Color(0xFFE9EDF7),
    brightBlack: Color(0xFF949AB3),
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
  static const display = 'Isophase Sans';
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
      onPrimary: c.onAccent,
      primaryContainer: c.accentSoft,
      onPrimaryContainer: c.accent,
      secondary: c.peri,
      onSecondary: c.onAccent,
      secondaryContainer: c.accentSoft,
      onSecondaryContainer: c.star,
      tertiary: c.violet,
      onTertiary: c.onAccent,
      error: c.red,
      onError: Colors.white,
      errorContainer: c.redSoft,
      onErrorContainer: c.red,
      surface: c.surface,
      onSurface: c.star,
      onSurfaceVariant: c.dim,
      surfaceContainerLowest: c.ink,
      surfaceContainerLow: c.surface,
      surfaceContainer: c.card,
      surfaceContainerHigh: c.elevated,
      surfaceContainerHighest: c.deep,
      outline: c.border,
      outlineVariant: c.border.withValues(alpha: 0.65),
    );

    final overlayStyle = brightness == Brightness.dark
        ? SystemUiOverlayStyle.light.copyWith(
            statusBarColor: Colors.transparent,
            systemNavigationBarColor: c.ink,
            systemNavigationBarIconBrightness: Brightness.light,
          )
        : SystemUiOverlayStyle.dark.copyWith(
            statusBarColor: Colors.transparent,
            systemNavigationBarColor: c.ink,
            systemNavigationBarIconBrightness: Brightness.dark,
          );

    return ThemeData(
      useMaterial3: true,
      brightness: brightness,
      colorScheme: scheme,
      scaffoldBackgroundColor: c.ink,
      fontFamily: PulsarFonts.display,
      textTheme: TextTheme(
        bodyLarge: TextStyle(color: c.star),
        bodyMedium: TextStyle(color: c.star),
        bodySmall: TextStyle(color: c.dim),
        titleLarge: PulsarFonts.displayStyle(size: 20, color: c.star),
        titleMedium: PulsarFonts.displayStyle(size: 16, color: c.star),
        labelLarge: TextStyle(color: c.star, fontWeight: FontWeight.w600),
      ),
      appBarTheme: AppBarTheme(
        backgroundColor: Colors.transparent,
        foregroundColor: c.star,
        elevation: 0,
        scrolledUnderElevation: 0,
        centerTitle: false,
        systemOverlayStyle: overlayStyle,
        iconTheme: IconThemeData(color: c.star),
        titleTextStyle: PulsarFonts.displayStyle(
          size: 18,
          weight: FontWeight.w600,
          color: c.star,
        ),
      ),
      filledButtonTheme: FilledButtonThemeData(
        style: FilledButton.styleFrom(
          backgroundColor: c.accent,
          foregroundColor: c.onAccent,
          disabledBackgroundColor: c.border.withValues(alpha: 0.45),
          disabledForegroundColor: c.muted,
          minimumSize: const Size(44, 44),
          shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(14)),
          textStyle: const TextStyle(
            fontFamily: PulsarFonts.display,
            fontSize: 14,
            fontWeight: FontWeight.w600,
          ),
        ),
      ),
      outlinedButtonTheme: OutlinedButtonThemeData(
        style: OutlinedButton.styleFrom(
          foregroundColor: c.star,
          side: BorderSide(color: c.border, width: 1.2),
          minimumSize: const Size(44, 44),
          shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(14)),
          textStyle: const TextStyle(
            fontFamily: PulsarFonts.display,
            fontSize: 14,
            fontWeight: FontWeight.w600,
          ),
        ),
      ),
      textButtonTheme: TextButtonThemeData(
        style: TextButton.styleFrom(
          foregroundColor: c.accent,
          minimumSize: const Size(44, 40),
          textStyle: const TextStyle(
            fontFamily: PulsarFonts.display,
            fontSize: 14,
            fontWeight: FontWeight.w600,
          ),
        ),
      ),
      segmentedButtonTheme: SegmentedButtonThemeData(
        style: ButtonStyle(
          backgroundColor: WidgetStateProperty.resolveWith((states) {
            if (states.contains(WidgetState.selected)) return c.accentSoft;
            return c.card;
          }),
          foregroundColor: WidgetStateProperty.resolveWith((states) {
            if (states.contains(WidgetState.selected)) return c.accent;
            return c.dim;
          }),
          side: WidgetStateProperty.all(BorderSide(color: c.border, width: 1)),
          shape: WidgetStateProperty.all(
            RoundedRectangleBorder(borderRadius: BorderRadius.circular(14)),
          ),
          textStyle: WidgetStateProperty.all(
            const TextStyle(
              fontFamily: PulsarFonts.display,
              fontSize: 13,
              fontWeight: FontWeight.w600,
            ),
          ),
        ),
      ),
      chipTheme: ChipThemeData(
        backgroundColor: c.card,
        selectedColor: c.accentSoft,
        side: BorderSide(color: c.border),
        labelStyle: TextStyle(color: c.star, fontSize: 12),
        secondaryLabelStyle: TextStyle(
          color: c.accent,
          fontSize: 12,
          fontWeight: FontWeight.w600,
        ),
        shape: const StadiumBorder(),
      ),
      inputDecorationTheme: InputDecorationTheme(
        filled: true,
        fillColor: c.card,
        labelStyle: TextStyle(color: c.dim),
        hintStyle: TextStyle(color: c.muted),
        helperStyle: TextStyle(color: c.dim, fontSize: 12),
        prefixIconColor: c.dim,
        suffixIconColor: c.dim,
        contentPadding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
        border: OutlineInputBorder(
          borderRadius: BorderRadius.circular(14),
          borderSide: BorderSide(color: c.border),
        ),
        enabledBorder: OutlineInputBorder(
          borderRadius: BorderRadius.circular(14),
          borderSide: BorderSide(color: c.border),
        ),
        focusedBorder: OutlineInputBorder(
          borderRadius: BorderRadius.circular(14),
          borderSide: BorderSide(color: c.accent, width: 1.6),
        ),
      ),
      dialogTheme: DialogThemeData(
        backgroundColor: c.elevated,
        surfaceTintColor: Colors.transparent,
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(22),
          side: BorderSide(color: c.border),
        ),
        titleTextStyle: PulsarFonts.displayStyle(size: 19, color: c.star),
        contentTextStyle: TextStyle(color: c.dim, fontSize: 14, height: 1.4),
      ),
      bottomSheetTheme: BottomSheetThemeData(
        backgroundColor: c.elevated,
        surfaceTintColor: Colors.transparent,
        shape: const RoundedRectangleBorder(
          borderRadius: BorderRadius.vertical(top: Radius.circular(24)),
        ),
      ),
      popupMenuTheme: PopupMenuThemeData(
        color: c.elevated,
        surfaceTintColor: Colors.transparent,
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(16),
          side: BorderSide(color: c.border),
        ),
        textStyle: TextStyle(color: c.star, fontSize: 14),
      ),
      listTileTheme: ListTileThemeData(
        iconColor: c.dim,
        textColor: c.star,
      ),
      switchTheme: SwitchThemeData(
        thumbColor: WidgetStateProperty.resolveWith((states) {
          if (states.contains(WidgetState.selected)) return c.onAccent;
          return c.dim;
        }),
        trackColor: WidgetStateProperty.resolveWith((states) {
          if (states.contains(WidgetState.selected)) return c.accent;
          return c.deep;
        }),
        trackOutlineColor: WidgetStateProperty.resolveWith((states) {
          if (states.contains(WidgetState.selected)) return c.accent;
          return c.border;
        }),
      ),
      snackBarTheme: SnackBarThemeData(
        behavior: SnackBarBehavior.floating,
        backgroundColor: c.elevated,
        contentTextStyle: TextStyle(color: c.star),
      ),
      dividerTheme: DividerThemeData(
        color: c.border.withValues(alpha: 0.7),
        thickness: 0.75,
      ),
    );
  }
}

abstract final class PulsarHaptics {
  static void tap() => HapticFeedback.lightImpact();
  static void selection() => HapticFeedback.selectionClick();
  static void heavy() => HapticFeedback.mediumImpact();
}

/// Restrained Nebula backdrop: deep ink with subtle atmospheric bloom so cards
/// and text retain strong WCAG AA contrast everywhere on screen.
class PulsarBackdrop extends StatelessWidget {
  final Widget child;

  const PulsarBackdrop({super.key, required this.child});

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    return Stack(
      children: [
        Positioned.fill(
          child: DecoratedBox(decoration: BoxDecoration(color: c.ink)),
        ),
        Positioned.fill(
          child: DecoratedBox(
            decoration: BoxDecoration(
              gradient: RadialGradient(
                center: const Alignment(-0.6, -0.8),
                radius: 1.05,
                colors: c.isDark
                    ? const [Color(0x3330296A), Color(0x000B0E1A)]
                    : const [Color(0x44C7C0F5), Color(0x00F0F2FA)],
              ),
            ),
          ),
        ),
        Positioned.fill(
          child: DecoratedBox(
            decoration: BoxDecoration(
              gradient: RadialGradient(
                center: const Alignment(0.8, 0.15),
                radius: 0.95,
                colors: c.isDark
                    ? const [Color(0x2B0E2A40), Color(0x000B0E1A)]
                    : const [Color(0x44CBE6FA), Color(0x00F0F2FA)],
              ),
            ),
          ),
        ),
        child,
      ],
    );
  }
}

/// High-clarity translucent glass surface with a crisp rim border (no edge bars).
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
    final fill = tint ?? c.card.withValues(alpha: c.isDark ? 0.86 : 0.95);
    final rim = borderColor ?? c.border;

    return ClipRRect(
      borderRadius: BorderRadius.circular(borderRadius),
      child: BackdropFilter(
        filter: ImageFilter.blur(sigmaX: 12, sigmaY: 12),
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

/// Floating confirmation or error toast pill at top of screen.
class PulsarToastBanner extends StatelessWidget {
  final String text;
  final bool isError;

  const PulsarToastBanner({
    super.key,
    required this.text,
    this.isError = false,
  });

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    final statusColor = isError ? c.red : c.green;
    return SafeArea(
      bottom: false,
      child: Align(
        alignment: Alignment.topCenter,
        child: Padding(
          padding: const EdgeInsets.only(top: 10, left: 16, right: 16),
          child: PulsarGlass(
            borderRadius: 999,
            tint: c.elevated.withValues(alpha: 0.96),
            borderColor: statusColor.withValues(alpha: 0.6),
            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 10),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                Icon(
                  isError ? Icons.error_outline : Icons.check_circle,
                  size: 17,
                  color: statusColor,
                ),
                const SizedBox(width: 8),
                Flexible(
                  child: Text(
                    text,
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(
                      fontSize: 13,
                      fontWeight: FontWeight.w600,
                      color: c.star,
                    ),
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
