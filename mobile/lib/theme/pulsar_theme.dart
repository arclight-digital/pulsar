import 'dart:ui';
import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:xterm/xterm.dart';
import 'pulsar_theme_catalog.dart';

export 'pulsar_theme_catalog.dart';

/// Active Pulsar theme palette (`system_files/usr/share/pulsar/themes/*/theme.toml`),
/// tuned so every text/surface pair passes WCAG AA (>= 4.5:1) across all 24
/// themes (40 dark and light variants). Never marks state with a colored edge
/// bar (DESIGN.md): state is shown with fills, text color, dots, or rings.
class PulsarColors extends ThemeExtension<PulsarColors> {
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
  final Color terminalStatusBar;
  final Color backdropBloomPrimary;
  final Color backdropBloomSecondary;
  final List<Color> swatchDots;
  final TerminalTheme terminalTheme;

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
    required this.terminalStatusBar,
    required this.backdropBloomPrimary,
    required this.backdropBloomSecondary,
    required this.swatchDots,
    required this.terminalTheme,
  });

  bool get isDark => brightness == Brightness.dark;

  static const PulsarColors dark = PulsarThemeCatalog.defaultDark;
  static const PulsarColors light = PulsarThemeCatalog.defaultLight;

  static PulsarColors of(BuildContext context) {
    final ext = Theme.of(context).extension<PulsarColors>();
    if (ext != null) return ext;
    return Theme.of(context).brightness == Brightness.dark ? dark : light;
  }

  /// Default Pulsar dark terminal colors, kept as fallbacks when no context is available.
  static const terminalBackground = Color(0xFF0B0E1A);
  static const terminalForeground = Color(0xFFEDF1FA);
  static const terminalCaret = Color(0xFF3ECBFF);

  @override
  PulsarColors copyWith({
    Brightness? brightness,
    Color? ink,
    Color? surface,
    Color? card,
    Color? elevated,
    Color? deep,
    Color? border,
    Color? star,
    Color? dim,
    Color? muted,
    Color? accent,
    Color? onAccent,
    Color? accentSoft,
    Color? peri,
    Color? violet,
    Color? green,
    Color? greenSoft,
    Color? orange,
    Color? orangeSoft,
    Color? red,
    Color? redSoft,
    Color? terminalStatusBar,
    Color? backdropBloomPrimary,
    Color? backdropBloomSecondary,
    List<Color>? swatchDots,
    TerminalTheme? terminalTheme,
  }) {
    return PulsarColors(
      brightness: brightness ?? this.brightness,
      ink: ink ?? this.ink,
      surface: surface ?? this.surface,
      card: card ?? this.card,
      elevated: elevated ?? this.elevated,
      deep: deep ?? this.deep,
      border: border ?? this.border,
      star: star ?? this.star,
      dim: dim ?? this.dim,
      muted: muted ?? this.muted,
      accent: accent ?? this.accent,
      onAccent: onAccent ?? this.onAccent,
      accentSoft: accentSoft ?? this.accentSoft,
      peri: peri ?? this.peri,
      violet: violet ?? this.violet,
      green: green ?? this.green,
      greenSoft: greenSoft ?? this.greenSoft,
      orange: orange ?? this.orange,
      orangeSoft: orangeSoft ?? this.orangeSoft,
      red: red ?? this.red,
      redSoft: redSoft ?? this.redSoft,
      terminalStatusBar: terminalStatusBar ?? this.terminalStatusBar,
      backdropBloomPrimary: backdropBloomPrimary ?? this.backdropBloomPrimary,
      backdropBloomSecondary:
          backdropBloomSecondary ?? this.backdropBloomSecondary,
      swatchDots: swatchDots ?? this.swatchDots,
      terminalTheme: terminalTheme ?? this.terminalTheme,
    );
  }

  @override
  PulsarColors lerp(ThemeExtension<PulsarColors>? other, double t) {
    if (other is! PulsarColors) return this;
    Color l(Color a, Color b) => Color.lerp(a, b, t) ?? (t < 0.5 ? a : b);
    final ta = terminalTheme;
    final tb = other.terminalTheme;
    return PulsarColors(
      brightness: t < 0.5 ? brightness : other.brightness,
      ink: l(ink, other.ink),
      surface: l(surface, other.surface),
      card: l(card, other.card),
      elevated: l(elevated, other.elevated),
      deep: l(deep, other.deep),
      border: l(border, other.border),
      star: l(star, other.star),
      dim: l(dim, other.dim),
      muted: l(muted, other.muted),
      accent: l(accent, other.accent),
      onAccent: l(onAccent, other.onAccent),
      accentSoft: l(accentSoft, other.accentSoft),
      peri: l(peri, other.peri),
      violet: l(violet, other.violet),
      green: l(green, other.green),
      greenSoft: l(greenSoft, other.greenSoft),
      orange: l(orange, other.orange),
      orangeSoft: l(orangeSoft, other.orangeSoft),
      red: l(red, other.red),
      redSoft: l(redSoft, other.redSoft),
      terminalStatusBar: l(terminalStatusBar, other.terminalStatusBar),
      backdropBloomPrimary: l(backdropBloomPrimary, other.backdropBloomPrimary),
      backdropBloomSecondary:
          l(backdropBloomSecondary, other.backdropBloomSecondary),
      swatchDots: t < 0.5 ? swatchDots : other.swatchDots,
      terminalTheme: TerminalTheme(
        cursor: l(ta.cursor, tb.cursor),
        selection: l(ta.selection, tb.selection),
        foreground: l(ta.foreground, tb.foreground),
        background: l(ta.background, tb.background),
        black: l(ta.black, tb.black),
        red: l(ta.red, tb.red),
        green: l(ta.green, tb.green),
        yellow: l(ta.yellow, tb.yellow),
        blue: l(ta.blue, tb.blue),
        magenta: l(ta.magenta, tb.magenta),
        cyan: l(ta.cyan, tb.cyan),
        white: l(ta.white, tb.white),
        brightBlack: l(ta.brightBlack, tb.brightBlack),
        brightRed: l(ta.brightRed, tb.brightRed),
        brightGreen: l(ta.brightGreen, tb.brightGreen),
        brightYellow: l(ta.brightYellow, tb.brightYellow),
        brightBlue: l(ta.brightBlue, tb.brightBlue),
        brightMagenta: l(ta.brightMagenta, tb.brightMagenta),
        brightCyan: l(ta.brightCyan, tb.brightCyan),
        brightWhite: l(ta.brightWhite, tb.brightWhite),
        searchHitBackground: l(ta.searchHitBackground, tb.searchHitBackground),
        searchHitBackgroundCurrent:
            l(ta.searchHitBackgroundCurrent, tb.searchHitBackgroundCurrent),
        searchHitForeground: l(ta.searchHitForeground, tb.searchHitForeground),
      ),
    );
  }
}

abstract final class PulsarFonts {
  static const display = 'Isophase Sans';
  static const mono = 'Isophase Mono';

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
  static ThemeData build(
    Brightness brightness, {
    String themeId = PulsarThemeCatalog.defaultId,
  }) {
    final c = PulsarThemeCatalog.byId(themeId).resolve(brightness);
    return buildFor(c);
  }

  static ThemeData buildFor(PulsarColors c) {
    final brightness = c.brightness;
    final onError = c.red.computeLuminance() > 0.35
        ? const Color(0xFF0B0E1A)
        : Colors.white;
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
      onError: onError,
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
      extensions: [c],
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

/// Restrained atmospheric backdrop using the active theme's ink and wallpaper
/// bloom hues so cards and text retain strong WCAG AA contrast everywhere.
class PulsarBackdrop extends StatelessWidget {
  final Widget child;

  const PulsarBackdrop({super.key, required this.child});

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    final clearInk = c.ink.withValues(alpha: 0.0);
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
                colors: [c.backdropBloomPrimary, clearInk],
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
                colors: [c.backdropBloomSecondary, clearInk],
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
/// Gives a control drawn smaller than a fingertip a 48 px area to tap. Goes
/// inside the `InkWell`, around what it draws.
class PulsarTapArea extends StatelessWidget {
  static const double size = 48;

  final Widget child;

  const PulsarTapArea({super.key, required this.child});

  @override
  Widget build(BuildContext context) {
    return ConstrainedBox(
      constraints: const BoxConstraints(minWidth: size, minHeight: size),
      child: Center(widthFactor: 1, heightFactor: 1, child: child),
    );
  }
}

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
