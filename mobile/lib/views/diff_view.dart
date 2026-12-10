import 'package:flutter/material.dart';
import '../models/pulsar_models.dart';
import '../state/app_state.dart';
import '../theme/pulsar_theme.dart';

class DiffView extends StatefulWidget {
  final AppState appState;
  final HostConfig host;
  final PulsarSession session;
  final ValueChanged<String>? onPasteIntoTerminal;

  const DiffView({
    super.key,
    required this.appState,
    required this.host,
    required this.session,
    this.onPasteIntoTerminal,
  });

  @override
  State<DiffView> createState() => _DiffViewState();
}

class _DiffViewState extends State<DiffView> {
  bool _lastTurnOnly = false;
  bool _wrapLines = false;
  final Set<String> _collapsed = {};
  final Map<String, GlobalKey> _fileKeys = {};

  List<DiffFile> _files = [];
  bool _loading = true;
  String? _error;

  @override
  void initState() {
    super.initState();
    _loadDiff();
  }

  Future<void> _loadDiff() async {
    setState(() {
      _loading = true;
      _error = null;
    });
    try {
      final raw = await widget.appState
          .transportFor(widget.host)
          .fetchDiff(widget.session.name, lastTurnOnly: _lastTurnOnly);
      if (!mounted) return;
      final parsed = UnifiedDiffParser.parse(raw);
      setState(() {
        _files = parsed;
        _loading = false;
      });
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _error = e.toString();
        _loading = false;
      });
    }
  }

  void _jumpToFile(DiffFile file) {
    setState(() => _collapsed.remove(file.id));
    final key = _fileKeys[file.id];
    if (key?.currentContext != null) {
      Scrollable.ensureVisible(
        key!.currentContext!,
        duration: const Duration(milliseconds: 240),
        curve: Curves.easeOut,
      );
    }
  }

  Future<void> _openLineComment(DiffFile file, DiffLine line, int lineNum) async {
    PulsarHaptics.tap();
    final c = PulsarColors.of(context);
    final controller = TextEditingController();

    await showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      backgroundColor: c.elevated,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(24)),
      ),
      builder: (ctx) {
        return Padding(
          padding: EdgeInsets.only(
            bottom: MediaQuery.viewInsetsOf(ctx).bottom,
            left: 18,
            right: 18,
            top: 16,
          ),
          child: SafeArea(
            top: false,
            child: StatefulBuilder(
              builder: (ctx, setSheetState) {
                final canSend = controller.text.trim().isNotEmpty;
                final lineColor = switch (line.kind) {
                  DiffLineKind.added => c.green,
                  DiffLineKind.removed => c.red,
                  DiffLineKind.context => c.star,
                };
                final lineBg = switch (line.kind) {
                  DiffLineKind.added => c.greenSoft,
                  DiffLineKind.removed => c.redSoft,
                  DiffLineKind.context => c.surface,
                };
                return Padding(
                  padding: const EdgeInsets.only(bottom: 18),
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      Text(
                        'Comment on line',
                        style: PulsarFonts.displayStyle(size: 18, color: c.star),
                      ),
                      const SizedBox(height: 8),
                      Text(
                        '${file.path}:$lineNum',
                        style: PulsarFonts.monoStyle(
                          size: 12,
                          weight: FontWeight.w600,
                          color: c.peri,
                        ),
                      ),
                      const SizedBox(height: 8),
                      Container(
                        padding: const EdgeInsets.all(10),
                        decoration: BoxDecoration(
                          color: lineBg,
                          borderRadius: BorderRadius.circular(10),
                          border: Border.all(color: c.border),
                        ),
                        child: Text(
                          line.text.isEmpty ? ' ' : line.text,
                          style: PulsarFonts.monoStyle(size: 12, color: lineColor),
                        ),
                      ),
                      const SizedBox(height: 12),
                      TextField(
                        controller: controller,
                        autofocus: true,
                        minLines: 2,
                        maxLines: 6,
                        style: TextStyle(color: c.star),
                        onChanged: (_) => setSheetState(() {}),
                        decoration: const InputDecoration(
                          hintText: 'Comment on this line…',
                        ),
                      ),
                      const SizedBox(height: 14),
                      Row(
                        children: [
                          if (widget.onPasteIntoTerminal != null &&
                              widget.session.state != SessionState.ended) ...[
                            Expanded(
                              child: FilledButton.icon(
                                onPressed: !canSend
                                    ? null
                                    : () {
                                        final text =
                                            '${file.path}:$lineNum: ${controller.text.trim()}';
                                        Navigator.pop(ctx);
                                        widget.onPasteIntoTerminal!(text);
                                      },
                                icon: const Icon(Icons.terminal, size: 17),
                                label: const Text('Paste into prompt'),
                              ),
                            ),
                            const SizedBox(width: 8),
                          ],
                          Expanded(
                            child: OutlinedButton(
                              onPressed: !canSend
                                  ? null
                                  : () async {
                                      final text =
                                          '${file.path}:$lineNum: ${controller.text.trim()}';
                                      Navigator.pop(ctx);
                                      try {
                                        await widget.appState
                                            .transportFor(widget.host)
                                            .sendMessage(
                                              to: widget.session.name,
                                              from: 'mobile',
                                              text: text,
                                            );
                                        PulsarHaptics.heavy();
                                        widget.appState
                                            .showToast('Sent comment to Inbox');
                                        await widget.appState
                                            .refresh(silent: true);
                                      } catch (_) {
                                        widget.appState.showToast(
                                          'Could not send comment',
                                          isError: true,
                                        );
                                      }
                                    },
                              child: const Text('Send to Inbox'),
                            ),
                          ),
                        ],
                      ),
                    ],
                  ),
                );
              },
            ),
          ),
        );
      },
    );
    controller.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    final totalAdd = _files.fold<int>(0, (sum, f) => sum + f.additions);
    final totalDel = _files.fold<int>(0, (sum, f) => sum + f.deletions);

    return Column(
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(12, 0, 12, 8),
          child: Container(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
            decoration: BoxDecoration(
              color: c.card,
              borderRadius: BorderRadius.circular(18),
              border: Border.all(color: c.border),
            ),
            child: Column(
              children: [
                Row(
                  children: [
                    SegmentedButton<bool>(
                      showSelectedIcon: false,
                      segments: const [
                        ButtonSegment(value: false, label: Text('All changes')),
                        ButtonSegment(value: true, label: Text('Last turn')),
                      ],
                      selected: {_lastTurnOnly},
                      onSelectionChanged: (set) {
                        PulsarHaptics.selection();
                        setState(() => _lastTurnOnly = set.first);
                        _loadDiff();
                      },
                    ),
                    const Spacer(),
                    if (_files.length > 1)
                      PopupMenuButton<DiffFile>(
                        tooltip: 'Jump to file',
                        icon: Icon(Icons.list_rounded, size: 21, color: c.dim),
                        onSelected: _jumpToFile,
                        itemBuilder: (_) => [
                          for (final f in _files)
                            PopupMenuItem(
                              value: f,
                              child: Text(
                                '${f.fileName} (+${f.additions} -${f.deletions})',
                                style: PulsarFonts.monoStyle(size: 12, color: c.star),
                              ),
                            ),
                        ],
                      ),
                    IconButton(
                      tooltip: _wrapLines ? 'Unwrap lines' : 'Wrap lines',
                      onPressed: () {
                        PulsarHaptics.selection();
                        setState(() => _wrapLines = !_wrapLines);
                      },
                      icon: Icon(
                        _wrapLines ? Icons.wrap_text : Icons.swap_horiz,
                        size: 20,
                        color: _wrapLines ? c.accent : c.dim,
                      ),
                    ),
                    IconButton(
                      tooltip: 'Reload changes',
                      onPressed: () {
                        PulsarHaptics.tap();
                        _loadDiff();
                      },
                      icon: Icon(Icons.refresh, size: 20, color: c.dim),
                    ),
                  ],
                ),
                if (_files.isNotEmpty) ...[
                  const SizedBox(height: 8),
                  Row(
                    children: [
                      Text(
                        _files.length == 1 ? '1 file' : '${_files.length} files',
                        style: PulsarFonts.monoStyle(size: 11, color: c.dim),
                      ),
                      const SizedBox(width: 10),
                      Text(
                        '+$totalAdd',
                        style: PulsarFonts.monoStyle(
                          size: 11,
                          weight: FontWeight.w700,
                          color: c.green,
                        ),
                      ),
                      const SizedBox(width: 6),
                      Text(
                        '-$totalDel',
                        style: PulsarFonts.monoStyle(
                          size: 11,
                          weight: FontWeight.w700,
                          color: c.red,
                        ),
                      ),
                      const Spacer(),
                      Text(
                        'Tap a line to comment',
                        style: TextStyle(fontSize: 11, color: c.muted),
                      ),
                    ],
                  ),
                ],
              ],
            ),
          ),
        ),
        Expanded(child: _buildBody(context)),
      ],
    );
  }

  Widget _buildBody(BuildContext context) {
    final c = PulsarColors.of(context);
    if (_loading) {
      return const Center(child: CircularProgressIndicator());
    }
    if (_error != null) {
      return Center(
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(Icons.warning_amber_rounded, size: 40, color: c.red),
              const SizedBox(height: 8),
              Text(
                'Could not load changes',
                style: PulsarFonts.displayStyle(size: 16, color: c.star),
              ),
              const SizedBox(height: 4),
              Text(_error!, textAlign: TextAlign.center, style: TextStyle(color: c.dim)),
              const SizedBox(height: 14),
              OutlinedButton.icon(
                onPressed: _loadDiff,
                icon: const Icon(Icons.refresh, size: 17),
                label: const Text('Try again'),
              ),
            ],
          ),
        ),
      );
    }
    if (_files.isEmpty) {
      return Center(
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(Icons.check_circle_outline, size: 42, color: c.green),
              const SizedBox(height: 10),
              Text(
                'No changes',
                style: PulsarFonts.displayStyle(size: 18, color: c.star),
              ),
              const SizedBox(height: 4),
              Text(
                _lastTurnOnly
                    ? "The agent's last turn changed no files."
                    : 'The checkout matches how it was when the session started.',
                textAlign: TextAlign.center,
                style: TextStyle(fontSize: 13, color: c.dim, height: 1.4),
              ),
            ],
          ),
        ),
      );
    }

    return ListView.separated(
      padding: const EdgeInsets.fromLTRB(12, 4, 12, 24),
      itemCount: _files.length,
      separatorBuilder: (_, __) => const SizedBox(height: 12),
      itemBuilder: (context, index) {
        final file = _files[index];
        final key = _fileKeys.putIfAbsent(file.id, GlobalKey.new);
        return _buildFileCard(context, file, key);
      },
    );
  }

  Widget _buildFileCard(BuildContext context, DiffFile file, GlobalKey key) {
    final c = PulsarColors.of(context);
    final collapsed = _collapsed.contains(file.id);
    final codeGround = c.isDark ? c.ink : c.card;

    Widget hunksWidget() {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          for (final hunk in file.hunks) ...[
            Container(
              width: _wrapLines ? double.infinity : null,
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
              color: c.isDark ? c.elevated : c.surface,
              child: Text(
                hunk.header,
                style: PulsarFonts.monoStyle(
                  size: 11,
                  weight: FontWeight.w600,
                  color: c.peri,
                ),
              ),
            ),
            for (final line in hunk.lines)
              _DiffLineTile(
                line: line,
                wrap: _wrapLines,
                onTap: () {
                  final num = line.newLine ?? line.oldLine;
                  if (num != null) _openLineComment(file, line, num);
                },
              ),
          ],
        ],
      );
    }

    return Container(
      key: key,
      decoration: BoxDecoration(
        color: codeGround,
        borderRadius: BorderRadius.circular(16),
        border: Border.all(color: c.border),
      ),
      clipBehavior: Clip.antiAlias,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          InkWell(
            onTap: () {
              PulsarHaptics.selection();
              setState(() {
                if (collapsed) {
                  _collapsed.remove(file.id);
                } else {
                  _collapsed.add(file.id);
                }
              });
            },
            child: Container(
              constraints: const BoxConstraints(minHeight: 46),
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
              color: c.isDark ? c.card : c.surface,
              child: Row(
                children: [
                  Icon(
                    collapsed
                        ? Icons.keyboard_arrow_right
                        : Icons.keyboard_arrow_down,
                    size: 18,
                    color: c.dim,
                  ),
                  const SizedBox(width: 6),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          file.fileName,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: PulsarFonts.monoStyle(
                            size: 12,
                            weight: FontWeight.w700,
                            color: c.star,
                          ),
                        ),
                        if (file.directoryPath.isNotEmpty)
                          Text(
                            file.directoryPath,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: PulsarFonts.monoStyle(
                              size: 10,
                              color: c.dim,
                            ),
                          ),
                      ],
                    ),
                  ),
                  Text(
                    '+${file.additions}',
                    style: PulsarFonts.monoStyle(
                      size: 11,
                      weight: FontWeight.w700,
                      color: c.green,
                    ),
                  ),
                  const SizedBox(width: 6),
                  Text(
                    '-${file.deletions}',
                    style: PulsarFonts.monoStyle(
                      size: 11,
                      weight: FontWeight.w700,
                      color: c.red,
                    ),
                  ),
                ],
              ),
            ),
          ),
          if (!collapsed)
            _wrapLines
                ? hunksWidget()
                : SingleChildScrollView(
                    scrollDirection: Axis.horizontal,
                    child: ConstrainedBox(
                      constraints: BoxConstraints(
                        minWidth: MediaQuery.sizeOf(context).width - 26,
                      ),
                      child: hunksWidget(),
                    ),
                  ),
        ],
      ),
    );
  }
}

class _DiffLineTile extends StatelessWidget {
  final DiffLine line;
  final bool wrap;
  final VoidCallback onTap;

  const _DiffLineTile({
    required this.line,
    required this.wrap,
    required this.onTap,
  });

  @override
  Widget build(BuildContext context) {
    final c = PulsarColors.of(context);
    final (prefix, fg, bg) = switch (line.kind) {
      DiffLineKind.added => ('+', c.green, c.greenSoft),
      DiffLineKind.removed => ('-', c.red, c.redSoft),
      DiffLineKind.context => (' ', c.star, Colors.transparent),
    };
    final numStr = (line.newLine ?? line.oldLine)?.toString() ?? '';

    return InkWell(
      onTap: onTap,
      child: Container(
        color: bg,
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          mainAxisSize: wrap ? MainAxisSize.max : MainAxisSize.min,
          children: [
            SizedBox(
              width: 34,
              child: Text(
                numStr,
                textAlign: TextAlign.right,
                style: PulsarFonts.monoStyle(size: 10, color: c.muted),
              ),
            ),
            const SizedBox(width: 8),
            if (wrap)
              Expanded(
                child: Text(
                  '$prefix${line.text}',
                  style: PulsarFonts.monoStyle(size: 12, color: fg),
                ),
              )
            else
              Text(
                '$prefix${line.text}',
                softWrap: false,
                style: PulsarFonts.monoStyle(size: 12, color: fg),
              ),
          ],
        ),
      ),
    );
  }
}
