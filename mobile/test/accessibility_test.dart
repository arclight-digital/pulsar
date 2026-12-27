import 'package:flutter/semantics.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:pulsar_agents/models/pulsar_models.dart';
import 'package:pulsar_agents/state/app_state.dart';
import 'package:pulsar_agents/theme/pulsar_theme.dart';
import 'package:pulsar_agents/views/home_screen.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// Diff lines are exempt: 48 px each would leave a dozen lines of code on a
/// phone, and a near miss only opens the comment box one line off.
bool _isDiffLine(SemanticsNode node) =>
    RegExp(r'^\d*\n?[ +-]').hasMatch(node.label);

List<String> _smallTargets(WidgetTester tester) {
  final small = <String>[];
  void visit(SemanticsNode node, Matrix4 toScreen, Rect? scroller) {
    final here = toScreen.multiplied(node.transform ?? Matrix4.identity());
    final data = node.getSemanticsData();
    if (!node.isInvisible &&
        !data.flagsCollection.isHidden &&
        (data.hasAction(SemanticsAction.tap) ||
            data.hasAction(SemanticsAction.longPress)) &&
        !_isDiffLine(node)) {
      final rect = MatrixUtils.transformRect(here, node.rect);
      final size = rect.size;
      // One that scrolls out of its list is cut off at the edge.
      final cut = scroller != null &&
          (rect.left <= scroller.left ||
              rect.right >= scroller.right ||
              rect.top <= scroller.top ||
              rect.bottom >= scroller.bottom);
      if (!cut && (size.width < 47.9 || size.height < 47.9)) {
        small.add('${size.width.toStringAsFixed(0)}x'
            '${size.height.toStringAsFixed(0)} '
            '"${data.label}${data.tooltip}"');
      }
    }
    final inside = data.flagsCollection.hasImplicitScrolling
        ? MatrixUtils.transformRect(here, node.rect)
        : scroller;
    node.visitChildren((child) {
      visit(child, here, inside);
      return true;
    });
  }

  final view = tester.view;
  final root =
      tester.binding.renderViews.first.owner!.semanticsOwner!.rootSemanticsNode!;
  final scale = 1 / view.devicePixelRatio;
  visit(root, Matrix4.identity()..scaleByDouble(scale, scale, 1, 1), null);
  return small;
}

void main() {
  setUpAll(() async {
    // The real fonts: the test font is wider and overflows where the app
    // doesn't.
    for (final (family, file) in [
      ('Isophase Sans', 'isophase-sans/IsophaseSans-Regular.ttf'),
      ('Isophase Sans', 'isophase-sans/IsophaseSans-Bold.ttf'),
      ('Isophase Mono', 'isophase-mono/IsophaseMono-Regular.ttf'),
    ]) {
      final loader = FontLoader(family)
        ..addFont(rootBundle.load('assets/fonts/$file'));
      await loader.load();
    }
  });
  setUp(() => SharedPreferences.setMockInitialValues({}));

  Future<AppState> open(WidgetTester tester, Size size) async {
    tester.view.physicalSize = size;
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final state = AppState();
    await state.setDemoMode(true);
    await state.refresh();
    await tester.pumpWidget(
      MaterialApp(
        theme: PulsarTheme.build(Brightness.dark),
        home: HomeScreen(appState: state, onConsumedPairCode: () {}),
      ),
    );
    await tester.pump(const Duration(milliseconds: 400));
    return state;
  }

  Future<void> check(WidgetTester tester, String where) async {
    for (var i = 0; i < 10; i++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
    expect(find.byType(CircularProgressIndicator), findsNothing, reason: where);
    expect(_smallTargets(tester), isEmpty, reason: where);
    final labels = await labeledTapTargetGuideline.evaluate(tester);
    expect(labels.passed, isTrue, reason: '$where: ${labels.reason}');
  }

  for (final width in [360.0, 430.0]) {
    testWidgets('phone, $width wide', (tester) async {
      final semantics = tester.ensureSemantics();
      final state = await open(tester, Size(width, 844));
      await check(tester, 'session list');
      await tester.tap(find.text('Raspberry Pi 4 arm64 image').first);
      await tester.pump(const Duration(milliseconds: 600));
      await check(tester, 'terminal');
      await tester.tap(find.text('Changes').first);
      await check(tester, 'changes');
      await tester.tap(find.text('Inbox').first);
      await check(tester, 'inbox');
      semantics.dispose();
      await tester.pumpWidget(const SizedBox());
      await tester.pump(const Duration(seconds: 6));
      state.dispose();
    });
  }

  testWidgets('tablet', (tester) async {
    final semantics = tester.ensureSemantics();
    final state = await open(tester, const Size(1280, 800));
    await check(tester, 'no session open');
    state.selectDestination(
      SessionDestination('rpi-port', hostId: HostConfig.demo.id),
    );
    await check(tester, 'terminal');
    await tester.tap(find.byKey(const ValueKey('status-bar-shell-toggle')));
    await check(tester, 'shell');
    await tester.tap(find.byKey(const ValueKey('status-bar-changes-toggle')));
    await check(tester, 'changes rail');
    await tester.tap(find.text('Inbox (1)').first);
    await check(tester, 'inbox rail');
    state.setTouchKeysCollapsed(true);
    await check(tester, 'touch keys hidden');
    state.setSidebarCompact(true);
    await check(tester, 'icon rail');
    semantics.dispose();
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 6));
    state.dispose();
  });
}
