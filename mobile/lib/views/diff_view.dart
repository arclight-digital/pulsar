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
      backgroundColor: Colors.transparent,
      builder: (ctx) {
        return Padding(
          padding: EdgeInsets.only(
            bottom: MediaQuery.viewInsetsOf(ctx).bottom,
          ),
          child: PulsarGlass(
            borderRadius: 24,
            padding: const EdgeInsets.fromLTRB(18, 16, 18, 22),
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
                  return Column(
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
                      const SizedBox(height: 6),
                      Container(
                        padding: const EdgeInsets.all(10),
                        decoration: BoxDecoration(
                          color: PulsarColors.terminalBackground,
                          borderRadius: BorderRadius.circular(10),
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
                        onChanged: (_) => setSheetState(() {}),
                        decoration: const InputDecoration(
                          hintText: 'Ask the agent to change or explain this line…',
                          border: OutlineInputBorder(),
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
                                label: const Text('Paste to prompt'),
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
                                      await widget.appState
                                          .transportFor(widget.host)
                                          .sendMessage(
                                            to: widget.session.name,
                                            from: 'mobile',
                                            text: text,
                                          );
                                      PulsarHaptics.heavy();
                                      widget.appState.showToast('Sent comment to Inbox');
                                      await widget.appState.refresh(silent: true);
                                    },
                              child: const Text('Send to Inbox'),
                            ),
                          ),
                        ],
                      ),
                    ],
                  );
                },
              ),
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
          padding: const EdgeInsets.fromLTRB(12, 0, 12, 6),
          child: PulsarGlass(
            borderRadius: 18,
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
            child: Column(
              children: [
                Row(
                  children: [
                    SegmentedButton<bool>(
                      showSelectedIcon: false,
                      segments: const [
                        ButtonSegment(value: false, label: Text('All')),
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
                        icon: const Icon(Icons.list_rounded, size: 20),
                        onSelected: _jumpToFile,
                        itemBuilder: (_) => [
                          for (final f in _files)
                            PopupMenuItem(
                              value: f,
                              child: Text(
                                '${f.fileName} (+${f.additions} -${f.deletions})',
                                style: PulsarFonts.monoStyle(size: 12),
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
                        color: _wrapLines ? c.accent : c.muted,
                      ),
                    ),
                    IconButton(
                      tooltip: 'Reload changes',
                      onPressed: () {
                        PulsarHaptics.tap();
                        _loadDiff();
                      },
                      icon: const Icon(Icons.refresh, size: 20),
                    ),
                  ],
                ),
                if (_files.isNotEmpty) ...[
                  const SizedBox(height: 6),
                  Row(
                    children: [
                      Text(
                        _files.length == 1 ? '1 file' : '${_files.length} files',
                        style: PulsarFonts.monoStyle(size: 11, color: c.muted),
                      ),
                      const SizedBox(width: 10),
                      Text(
                        '+$totalAdd',
                        style: PulsarFonts.monoStyle(
                          size: 11,
                          weight: FontWeight.w600,
                          color: c.green,
                        ),
                      ),
                      const SizedBox(width: 6),
                      Text(
                        '-$totalDel',
                        style: PulsarFonts.monoStyle(
                          size: 11,
                          weight: FontWeight.w600,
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
              Text(_error!, textAlign: TextAlign.center, style: TextStyle(color: c.muted)),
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
                style: TextStyle(fontSize: 13, color: c.muted),
              ),
            ],
          ),
        ),
      );
    }

    return ListView.separated(
      padding: const EdgeInsets.fromLTRB(12, 6, 12, 24),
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

    Widget hunksWidget() {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          for (final hunk in file.hunks) ...[
            Container(
              width: _wrapLines ? double.infinity : null,
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
              color: c.deep.withValues(alpha: 0.45),
              child: Text(
                hunk.header,
                style: PulsarFonts.monoStyle(size: 11, color: c.peri),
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
        color: PulsarColors.terminalBackground.withValues(alpha: 0.94),
        borderRadius: BorderRadius.circular(16),
        border: Border.all(color: c.muted.withValues(alpha: 0.2)),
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
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
              color: PulsarColors.dark.deep.withValues(alpha: 0.65),
              child: Row(
                children: [
                  Icon(
                    collapsed
                        ? Icons.keyboard_arrow_right
                        : Icons.keyboard_arrow_down,
                    size: 16,
                    color: PulsarColors.dark.muted,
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
                            color: PulsarColors.dark.star,
                          ),
                        ),
                        if (file.directoryPath.isNotEmpty)
                          Text(
                            file.directoryPath,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: PulsarFonts.monoStyle(
                              size: 10,
                              color: PulsarColors.dark.muted,
                            ),
                          ),
                      ],
                    ),
                  ),
                  Text(
                    '+${file.additions}',
                    style: PulsarFonts.monoStyle(
                      size: 11,
                      weight: FontWeight.w600,
                      color: PulsarColors.dark.green,
                    ),
                  ),
                  const SizedBox(width: 5),
                  Text(
                    '-${file.deletions}',
                    style: PulsarFonts.monoStyle(
                      size: 11,
                      weight: FontWeight.w600,
                      color: PulsarColors.dark.red,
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
    const c = PulsarColors.dark;
    final (prefix, fg, bg) = switch (line.kind) {
      DiffLineKind.added => ('+', c.green, c.green.withValues(alpha: 0.11)),
      DiffLineKind.removed => ('-', c.red, c.red.withValues(alpha: 0.11)),
      DiffLineKind.context => (' ', c.star, Colors.transparent),
    };
    final numStr = (line.newLine ?? line.oldLine)?.toString() ?? '';

    return InkWell(
      onTap: onTap,
      child: Container(
        color: bg,
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2.5),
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
