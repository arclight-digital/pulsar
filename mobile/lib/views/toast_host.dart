import 'package:material_ui/material_ui.dart';
import '../state/app_state.dart';
import '../theme/pulsar_theme.dart';

/// Draws `AppState`'s toast above the navigator, so a failure shows on
/// whichever screen or sheet the user is on.
class PulsarToastHost extends StatelessWidget {
  final AppState appState;
  final Widget child;

  const PulsarToastHost({
    super.key,
    required this.appState,
    required this.child,
  });

  @override
  Widget build(BuildContext context) {
    return Stack(
      children: [
        child,
        ListenableBuilder(
          listenable: appState,
          builder: (context, _) {
            final toast = appState.toastMessage;
            if (toast == null) return const SizedBox.shrink();
            return IgnorePointer(
              child: Material(
                type: MaterialType.transparency,
                child: PulsarToastBanner(
                  text: toast,
                  isError: appState.toastIsError,
                ),
              ),
            );
          },
        ),
      ],
    );
  }
}
