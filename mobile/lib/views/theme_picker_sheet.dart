import 'package:material_ui/material_ui.dart';
import '../state/app_state.dart';
import '../theme/pulsar_theme.dart';

/// Opens the 24-theme picker: centered dialog on tablets, tall bottom sheet on phones.
Future<void> showThemePicker(BuildContext context, AppState appState) {
  final isTablet = MediaQuery.sizeOf(context).width >= 700;
  if (isTablet) {
    return showDialog<void>(
      context: context,
      builder: (dialogCtx) {
        final c = PulsarColors.of(dialogCtx);
        return Dialog(
          backgroundColor: c.elevated,
          surfaceTintColor: Colors.transparent,
          insetPadding: const EdgeInsets.symmetric(horizontal: 28, vertical: 28),
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(22),
            side: BorderSide(color: c.border),
          ),
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 680, maxHeight: 740),
            child: ClipRRect(
              borderRadius: BorderRadius.circular(22),
              child: ThemePickerSheet(
                appState: appState,
                isDialog: true,
              ),
            ),
          ),
        );
      },
    );
  }

  return showModalBottomSheet<void>(
    context: context,
    isScrollControlled: true,
    useSafeArea: true,
    backgroundColor: Colors.transparent,
    builder: (_) => FractionallySizedBox(
      heightFactor: 0.88,
      child: ThemePickerSheet(appState: appState),
    ),
  );
}

class ThemePickerSheet extends StatelessWidget {
  final AppState appState;
  final bool isDialog;

  const ThemePickerSheet({
    super.key,
    required this.appState,
    this.isDialog = false,
  });

  Brightness _previewBrightness(BuildContext context) {
    return switch (appState.themeMode) {
      ThemeMode.dark => Brightness.dark,
      ThemeMode.light => Brightness.light,
      ThemeMode.system => MediaQuery.platformBrightnessOf(context),
    };
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: appState,
      builder: (context, _) {
        final c = PulsarColors.of(context);
        final active = appState.activeTheme;
        final previewBrightness = _previewBrightness(context);
        final activeModeLabel = switch ((active.supportsDark, active.supportsLight)) {
          (true, false) => 'Dark only',
          (false, true) => 'Light only',
          _ => c.isDark ? 'Dark' : 'Light',
        };
        final singleModeNote = !active.supportsBoth
            ? '${active.name} is ${active.supportsDark ? 'dark' : 'light'} only.'
            : null;

        final radius = isDialog
            ? BorderRadius.circular(22)
            : const BorderRadius.vertical(top: Radius.circular(24));

        return Material(
          key: const ValueKey('pulsar-theme-picker'),
          color: c.elevated,
          shape: RoundedRectangleBorder(
            borderRadius: radius,
            side: isDialog ? BorderSide.none : BorderSide(color: c.border),
          ),
          clipBehavior: Clip.antiAlias,
          child: SafeArea(
            top: false,
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                if (!isDialog)
                  Center(
                    child: Container(
                      margin: const EdgeInsets.only(top: 10, bottom: 2),
                      width: 36,
                      height: 4,
                      decoration: BoxDecoration(
                        color: c.border,
                        borderRadius: BorderRadius.circular(999),
                      ),
                    ),
                  ),
                Padding(
                  padding: EdgeInsets.fromLTRB(20, isDialog ? 16 : 10, 12, 10),
                  child: Row(
                    children: [
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(
                              'Themes',
                              style: PulsarFonts.displayStyle(
                                size: 20,
                                weight: FontWeight.w700,
                                color: c.star,
                              ),
                            ),
                            const SizedBox(height: 2),
                            Text(
                              '${active.name} · $activeModeLabel',
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: TextStyle(fontSize: 13, color: c.dim),
                            ),
                          ],
                        ),
                      ),
                      IconButton(
                        tooltip: 'Close',
                        onPressed: () => Navigator.of(context).pop(),
                        icon: Icon(Icons.close, size: 20, color: c.dim),
                      ),
                    ],
                  ),
                ),
                Padding(
                  padding: const EdgeInsets.fromLTRB(20, 0, 20, 10),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      SegmentedButton<ThemeMode>(
                        key: const ValueKey('theme-mode-selector'),
                        showSelectedIcon: false,
                        segments: const [
                          ButtonSegment<ThemeMode>(
                            value: ThemeMode.system,
                            icon: Icon(Icons.contrast, size: 16),
                            label: Text('System'),
                          ),
                          ButtonSegment<ThemeMode>(
                            value: ThemeMode.dark,
                            icon: Icon(Icons.dark_mode_outlined, size: 16),
                            label: Text('Dark'),
                          ),
                          ButtonSegment<ThemeMode>(
                            value: ThemeMode.light,
                            icon: Icon(Icons.light_mode_outlined, size: 16),
                            label: Text('Light'),
                          ),
                        ],
                        selected: {appState.themeMode},
                        onSelectionChanged: (selection) {
                          PulsarHaptics.selection();
                          appState.setThemeMode(selection.first);
                        },
                      ),
                      if (singleModeNote != null) ...[
                        const SizedBox(height: 6),
                        Text(
                          singleModeNote,
                          style: TextStyle(fontSize: 12, color: c.dim),
                        ),
                      ],
                    ],
                  ),
                ),
                Divider(height: 1, color: c.border.withValues(alpha: 0.7)),
                Expanded(
                  child: LayoutBuilder(
                    builder: (context, constraints) {
                      final columns = constraints.maxWidth >= 520 ? 3 : 2;
                      return ListView(
                        padding: const EdgeInsets.fromLTRB(16, 14, 16, 20),
                        children: [
                          for (final group in PulsarThemeGroup.values) ...[
                            _buildGroupSection(
                              context,
                              group: group,
                              columns: columns,
                              previewBrightness: previewBrightness,
                            ),
                          ],
                        ],
                      );
                    },
                  ),
                ),
              ],
            ),
          ),
        );
      },
    );
  }

  Widget _buildGroupSection(
    BuildContext context, {
    required PulsarThemeGroup group,
    required int columns,
    required Brightness previewBrightness,
  }) {
    final c = PulsarColors.of(context);
    final items =
        PulsarThemeCatalog.all.where((t) => t.group == group).toList();
    if (items.isEmpty) return const SizedBox.shrink();

    final rows = <List<PulsarThemeDefinition>>[];
    for (var i = 0; i < items.length; i += columns) {
      rows.add(items.sublist(
        i,
        i + columns > items.length ? items.length : i + columns,
      ));
    }

    return Padding(
      padding: const EdgeInsets.only(bottom: 18),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Padding(
            padding: const EdgeInsets.only(left: 4, bottom: 10),
            child: Row(
              children: [
                Text(
                  group.title,
                  style: PulsarFonts.displayStyle(
                    size: 13,
                    weight: FontWeight.w600,
                    color: c.dim,
                  ),
                ),
                const SizedBox(width: 6),
                Text(
                  '${items.length}',
                  style: PulsarFonts.monoStyle(
                    size: 11,
                    weight: FontWeight.w500,
                    color: c.muted,
                  ),
                ),
              ],
            ),
          ),
          for (var r = 0; r < rows.length; r++) ...[
            if (r > 0) const SizedBox(height: 10),
            Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                for (var col = 0; col < columns; col++) ...[
                  if (col > 0) const SizedBox(width: 10),
                  Expanded(
                    child: col < rows[r].length
                        ? _ThemePreviewCard(
                            theme: rows[r][col],
                            previewBrightness: previewBrightness,
                            selected: appState.themeId == rows[r][col].id,
                            onTap: () {
                              PulsarHaptics.selection();
                              appState.setThemeId(rows[r][col].id);
                            },
                          )
                        : const SizedBox.shrink(),
                  ),
                ],
              ],
            ),
          ],
        ],
      ),
    );
  }
}

/// Self-themed card styled after desktop `pulsar-theme-cards`: each card wears
/// its own backdrop blooms, terminal sample, 8 palette dots, and caption band.
class _ThemePreviewCard extends StatelessWidget {
  final PulsarThemeDefinition theme;
  final Brightness previewBrightness;
  final bool selected;
  final VoidCallback onTap;

  const _ThemePreviewCard({
    required this.theme,
    required this.previewBrightness,
    required this.selected,
    required this.onTap,
  });

  @override
  Widget build(BuildContext context) {
    final p = theme.resolve(previewBrightness);
    final clearInk = p.ink.withValues(alpha: 0.0);
    final dotsPillBg = p.isDark
        ? Colors.black.withValues(alpha: 0.42)
        : Colors.white.withValues(alpha: 0.72);
    final dotRim = p.isDark
        ? Colors.white.withValues(alpha: 0.24)
        : Colors.black.withValues(alpha: 0.16);

    return Semantics(
      button: true,
      selected: selected,
      label: '${theme.name}, ${theme.modeSummary}${selected ? ', active' : ''}',
      child: Material(
        color: Colors.transparent,
        child: InkWell(
          key: ValueKey('theme-card-${theme.id}'),
          borderRadius: BorderRadius.circular(16),
          onTap: onTap,
          child: AnimatedContainer(
            duration: const Duration(milliseconds: 140),
            decoration: BoxDecoration(
              color: p.card,
              borderRadius: BorderRadius.circular(16),
              border: Border.all(
                color: selected ? p.accent : p.border,
                width: selected ? 2.5 : 1.0,
              ),
            ),
            clipBehavior: Clip.antiAlias,
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              mainAxisSize: MainAxisSize.min,
              children: [
                SizedBox(
                  height: 64,
                  child: Stack(
                    fit: StackFit.expand,
                    children: [
                      DecoratedBox(decoration: BoxDecoration(color: p.ink)),
                      DecoratedBox(
                        decoration: BoxDecoration(
                          gradient: RadialGradient(
                            center: const Alignment(-0.65, -0.7),
                            radius: 1.15,
                            colors: [p.backdropBloomPrimary, clearInk],
                          ),
                        ),
                      ),
                      DecoratedBox(
                        decoration: BoxDecoration(
                          gradient: RadialGradient(
                            center: const Alignment(0.75, 0.35),
                            radius: 1.0,
                            colors: [p.backdropBloomSecondary, clearInk],
                          ),
                        ),
                      ),
                      // Subtle mini terminal lines in the theme's ANSI colors
                      Positioned(
                        left: 10,
                        top: 10,
                        child: Row(
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            Container(
                              width: 14,
                              height: 4,
                              decoration: BoxDecoration(
                                color: p.terminalTheme.green,
                                borderRadius: BorderRadius.circular(999),
                              ),
                            ),
                            const SizedBox(width: 4),
                            Container(
                              width: 24,
                              height: 4,
                              decoration: BoxDecoration(
                                color: p.terminalTheme.cyan,
                                borderRadius: BorderRadius.circular(999),
                              ),
                            ),
                            const SizedBox(width: 4),
                            Container(
                              width: 18,
                              height: 4,
                              decoration: BoxDecoration(
                                color: p.terminalTheme.foreground
                                    .withValues(alpha: 0.65),
                                borderRadius: BorderRadius.circular(999),
                              ),
                            ),
                          ],
                        ),
                      ),
                      if (selected)
                        Positioned(
                          top: 8,
                          right: 8,
                          child: Container(
                            padding: const EdgeInsets.symmetric(
                              horizontal: 7,
                              vertical: 2,
                            ),
                            decoration: BoxDecoration(
                              color: p.accent,
                              borderRadius: BorderRadius.circular(999),
                            ),
                            child: Row(
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                Icon(
                                  Icons.check,
                                  size: 11,
                                  color: p.onAccent,
                                ),
                                const SizedBox(width: 3),
                                Text(
                                  'Active',
                                  style: TextStyle(
                                    fontFamily: PulsarFonts.display,
                                    fontSize: 10,
                                    fontWeight: FontWeight.w700,
                                    color: p.onAccent,
                                  ),
                                ),
                              ],
                            ),
                          ),
                        ),
                      Positioned(
                        left: 8,
                        bottom: 8,
                        child: Container(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 6,
                            vertical: 4,
                          ),
                          decoration: BoxDecoration(
                            color: dotsPillBg,
                            borderRadius: BorderRadius.circular(999),
                          ),
                          child: Row(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              for (var i = 0; i < p.swatchDots.length; i++) ...[
                                if (i > 0) const SizedBox(width: 3.5),
                                Container(
                                  width: 8,
                                  height: 8,
                                  decoration: BoxDecoration(
                                    color: p.swatchDots[i],
                                    shape: BoxShape.circle,
                                    border: Border.all(
                                      color: dotRim,
                                      width: 0.75,
                                    ),
                                  ),
                                ),
                              ],
                            ],
                          ),
                        ),
                      ),
                    ],
                  ),
                ),
                Container(
                  color: p.card,
                  padding: const EdgeInsets.fromLTRB(10, 8, 10, 9),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        theme.name,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: PulsarFonts.displayStyle(
                          size: 13.5,
                          weight: FontWeight.w700,
                          color: p.star,
                        ),
                      ),
                      const SizedBox(height: 1),
                      Text(
                        theme.modeSummary,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(
                          fontSize: 11,
                          color: p.dim,
                        ),
                      ),
                    ],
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
