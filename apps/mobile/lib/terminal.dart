import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import 'keyboard.dart';
import 'ownership.dart';
import 'src/rust/api.dart' as native;
import 'surface.dart';
import 'theme.dart';

class TerminalPage extends StatefulWidget {
  const TerminalPage({super.key, required this.host, required this.session});
  final native.Host host;
  final native.Session session;

  @override
  State<TerminalPage> createState() => _TerminalPageState();
}

class _TerminalPageState extends State<TerminalPage> {
  late List<native.Terminal> panes = [widget.session.root];
  late String current = widget.session.root.id;
  final focus = FocusNode();
  final query = TextEditingController();
  native.Viewer? viewer;
  native.ViewerState? state;
  StreamSubscription<native.ViewerState>? updates;
  String? failure;
  String? notice;
  Timer? clearNotice;
  int generation = 0;
  bool searching = false;
  double zoom = 1;
  double previousScale = 1;
  double swipe = 0;
  bool switching = false;
  final surfaceKey = GlobalKey();
  int surfaceGeneration = 0;
  static const service = MethodChannel('ai.tokn.ctl/terminal-service');
  bool get supportsWakeLock => defaultTargetPlatform == TargetPlatform.android;
  bool serviceOpen = false;
  bool awake = false;

  @override
  void initState() {
    super.initState();
    if (supportsWakeLock) service.setMethodCallHandler(wakeChanged);
    attach(widget.session.root);
    refreshPanes();
  }

  Future<void> refreshPanes() async {
    try {
      final items = await widget.host.terminals(sessionId: widget.session.id);
      if (mounted && items.isNotEmpty) setState(() => panes = items);
    } catch (_) {
      // The root terminal remains usable on hosts without view support.
    }
  }

  // The viewer owns the SSH attachment and input lease for this page. Native
  // surfaces can disappear and return independently when switching apps.
  void detach() {
    generation++;
    focus.unfocus();
    clearNotice?.cancel();
    notice = null;
    updates?.cancel();
    updates = null;
    viewer?.close();
    viewer?.dispose();
    viewer = null;
    state = null;
  }

  @override
  void dispose() {
    if (supportsWakeLock) {
      service.setMethodCallHandler(null);
      updateService(false);
    }
    detach();
    query.dispose();
    focus.dispose();
    super.dispose();
  }

  native.Terminal get selected =>
      panes.where((p) => p.id == current).firstOrNull ?? widget.session.root;

  void showNotice(Object message) {
    clearNotice?.cancel();
    setState(() => notice = '$message');
    clearNotice = Timer(const Duration(seconds: 3), () {
      if (mounted) setState(() => notice = null);
    });
  }

  Future<void> wakeChanged(MethodCall call) async {
    if (!mounted || !serviceOpen || call.method != 'changed') return;
    setState(() => awake = call.arguments == true);
    if (call.arguments == null) {
      showNotice(
        'Android could not keep the terminal active in the background',
      );
    }
  }

  void updateService(bool connected) {
    if (!supportsWakeLock || connected == serviceOpen) return;
    serviceOpen = connected;
    if (!connected) awake = false;
    unawaited(serviceCommand(connected ? 'open' : 'close'));
  }

  Future<void> serviceCommand(String command) async {
    try {
      await service.invokeMethod<void>(command);
    } on PlatformException catch (error) {
      if (mounted) showNotice(error.message ?? 'Terminal service unavailable');
    }
  }

  Future<void> attach(native.Terminal pane) async {
    setState(() {
      detach();
      current = pane.id;
      failure = null;
      zoom = 1;
      searching = false;
    });
    final attempt = generation;
    void failed(Object error) {
      if (!mounted || attempt != generation) return;
      updateService(false);
      setState(() {
        detach();
        failure = '$error';
      });
    }

    try {
      final handle = await widget.host.attach(terminal: pane);
      if (!mounted || attempt != generation) {
        handle.close();
        handle.dispose();
        return;
      }
      setState(() => viewer = handle);
      updates = handle.states().listen(
        (next) {
          if (!mounted || attempt != generation) return;
          updateService(next.connected && !next.ended);
          final acquired = canWrite(next) && !canWrite(state);
          if (!canWrite(next) || next.reviewing) focus.unfocus();
          if (next.connected &&
              next.message != null &&
              state?.message != next.message) {
            showNotice(next.message!);
          } else if (next.message == null && notice == state?.message) {
            clearNotice?.cancel();
            notice = null;
          }
          setState(() => state = next);
          if (acquired && !next.reviewing && !searching) {
            WidgetsBinding.instance.addPostFrameCallback((_) {
              if (mounted && attempt == generation && canWrite(state)) {
                focus.requestFocus();
              }
            });
          }
        },
        onError: failed,
        onDone: () => failed('Terminal connection closed'),
      );
    } catch (error) {
      failed(error);
    }
  }

  Future<void> choosePane() async {
    await refreshPanes();
    if (!mounted) return;
    final choice = await showModalBottomSheet<native.Terminal>(
      context: context,
      showDragHandle: true,
      useSafeArea: true,
      builder: (context) => ListView(
        shrinkWrap: true,
        children: [
          const Padding(
            padding: EdgeInsets.fromLTRB(20, 0, 20, 12),
            child: Text('Panes', style: TextStyle(fontSize: 19)),
          ),
          for (final item in panes)
            ListTile(
              selected: item.id == current,
              title: Text(item.name, overflow: TextOverflow.ellipsis),
              subtitle: Text('${item.columns} × ${item.rows}'),
              leading: const Icon(Icons.terminal),
              trailing: item.id == current ? const Icon(Icons.check) : null,
              onTap: () => Navigator.pop(context, item),
            ),
        ],
      ),
    );
    if (choice != null && mounted && choice.id != current) await attach(choice);
  }

  void dispatch(void Function(native.Viewer) command) {
    final handle = viewer;
    if (handle == null) return;
    try {
      command(handle);
    } catch (error) {
      showNotice(error);
    }
  }

  void action(native.Action value) {
    final snapshot = state;
    if (snapshot == null) return;
    if (value == native.Action.live) {
      setState(() => searching = false);
      query.clear();
    }
    dispatch(
      (v) => v.action(
        action: value,
        epoch: snapshot.epoch,
        requestId: snapshot.requestId,
      ),
    );
  }

  void input(String text, {native.Key? key, bool paste = false}) {
    final snapshot = state;
    if (snapshot == null || !canWrite(snapshot) || snapshot.reviewing) return;
    dispatch(
      (v) => v.input(
        epoch: snapshot.epoch,
        revision: snapshot.revision,
        text: text,
        key: key,
        paste: paste,
      ),
    );
  }

  Future<void> paste() async {
    final snapshot = state;
    final handle = viewer;
    final text = (await Clipboard.getData(Clipboard.kTextPlain))?.text;
    if (!mounted || text == null || text.isEmpty) return;
    if (text.contains(RegExp(r'[\r\n\x00-\x1f]'))) {
      final confirmed = await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: const Text('Paste into this terminal?'),
          content: Text(text, maxLines: 6, overflow: TextOverflow.ellipsis),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: const Text('Cancel'),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(context, true),
              child: const Text('Paste'),
            ),
          ],
        ),
      );
      if (confirmed != true) return;
    }
    if (mounted &&
        handle == viewer &&
        snapshot?.revision == state?.revision &&
        snapshot?.epoch == state?.epoch) {
      input(text, paste: true);
    }
  }

  Future<void> copy() async {
    final handle = viewer;
    if (handle == null) return;
    try {
      final text = await handle.selection();
      if (text.isEmpty || !mounted || viewer != handle) return;
      await Clipboard.setData(ClipboardData(text: text));
      if (mounted && handle == viewer) showNotice('Copied selection');
    } catch (e) {
      if (mounted && handle == viewer) showNotice(e);
    }
  }

  void toggleKeyboard() {
    if (!canWrite(state) || searching || state?.reviewing == true) return;
    if (focus.hasFocus && MediaQuery.viewInsetsOf(context).bottom > 0) {
      focus.unfocus();
    } else {
      focus.requestFocus();
      SystemChannels.textInput.invokeMethod<void>('TextInput.show');
    }
  }

  void toggleZoom() {
    final width = surfaceKey.currentContext?.size?.width;
    if (width == null || width <= 0) return;
    // A portrait phone may only have room for 40 readable columns.
    // The zoom affects the local camera and never requests a PTY resize.
    final next = zoom > 1
        ? 1.0
        : (8.5 * selected.columns / width).clamp(1.25, 5.0);
    final factor = next / zoom;
    dispatch((v) => v.gesture(dx: 0, dy: 0, scale: factor));
    if (state?.reviewing != true) action(native.Action.live);
    setState(() => zoom = next);
  }

  Widget surface(native.Viewer handle) {
    final dpr = MediaQuery.devicePixelRatioOf(context);
    void select(native.Touch phase, Offset p) =>
        dispatch((v) => v.select(phase: phase, x: p.dx * dpr, y: p.dy * dpr));
    return GestureDetector(
      key: surfaceKey,
      behavior: HitTestBehavior.opaque,
      onTap: toggleKeyboard,
      onDoubleTap: toggleZoom,
      onLongPressStart: (d) => select(native.Touch.start, d.localPosition),
      onLongPressMoveUpdate: (d) =>
          select(native.Touch.extend, d.localPosition),
      onLongPressEnd: (d) => select(native.Touch.finish, d.localPosition),
      onScaleStart: (_) {
        previousScale = 1;
        swipe = 0;
        switching = false;
      },
      onScaleUpdate: (d) {
        final delta = d.focalPointDelta;
        if (d.pointerCount == 1 &&
            zoom == 1 &&
            panes.length > 1 &&
            state?.reviewing != true &&
            (switching || delta.dx.abs() > delta.dy.abs() * 2)) {
          switching = true;
          swipe += delta.dx;
          return;
        }
        switching = false;
        final next = (zoom * d.scale / previousScale).clamp(1.0, 5.0);
        final scale = next / zoom;
        final changeIcon = (zoom == 1) != (next == 1);
        zoom = next;
        if (changeIcon) setState(() {});
        previousScale = d.scale;
        final size = surfaceKey.currentContext?.size;
        final anchor = size == null
            ? Offset.zero
            : (size.center(Offset.zero) - d.localFocalPoint) * (scale - 1);
        final shift = delta * scale + anchor;
        dispatch(
          (v) =>
              v.gesture(dx: shift.dx * dpr, dy: shift.dy * dpr, scale: scale),
        );
      },
      onScaleEnd: (_) {
        if (!switching || swipe.abs() < 65) return;
        final index = panes.indexWhere((p) => p.id == current);
        if (index >= 0) {
          attach(panes[(index + (swipe < 0 ? 1 : -1)) % panes.length]);
        }
      },
      child: TerminalSurface(
        key: ValueKey((handle, surfaceGeneration)),
        viewer: handle,
        name: widget.session.name,
      ),
    );
  }

  void find(bool previous) {
    if (query.text.isNotEmpty) {
      dispatch((v) => v.find(text: query.text, previous: previous));
    }
  }

  PreferredSizeWidget header() {
    if (searching) {
      return AppBar(
        leading: IconButton(
          tooltip: 'Close search',
          onPressed: () => action(native.Action.live),
          icon: const Icon(Icons.close),
        ),
        title: TextField(
          controller: query,
          autofocus: true,
          autocorrect: false,
          onSubmitted: (_) => find(false),
          decoration: const InputDecoration(
            hintText: 'Find in history',
            isDense: true,
          ),
        ),
        actions: [
          IconButton(
            tooltip: 'Previous',
            icon: const Icon(Icons.keyboard_arrow_up),
            onPressed: () => find(true),
          ),
          IconButton(
            tooltip: 'Next',
            icon: const Icon(Icons.keyboard_arrow_down),
            onPressed: () => find(false),
          ),
        ],
      );
    }
    final index = panes.indexWhere((p) => p.id == current);
    return AppBar(
      titleSpacing: 0,
      title: InkWell(
        onTap: choosePane,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              widget.session.name,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: const TextStyle(fontSize: 16),
            ),
            Text(
              index < 0
                  ? 'Choose pane  ▾'
                  : 'Pane ${index + 1} of ${panes.length}  ▾',
              style: const TextStyle(color: muted, fontSize: 12),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
            ),
          ],
        ),
      ),
      actions: [
        if (canWrite(state) && state?.reviewing != true)
          IconButton(
            tooltip: 'Paste',
            onPressed: paste,
            icon: const Icon(Icons.content_paste, size: 20),
          ),
        IconButton(
          tooltip: 'Search history',
          onPressed: state == null
              ? null
              : () => setState(() => searching = true),
          icon: const Icon(Icons.search),
        ),
        IconButton(
          tooltip: zoom > 1 ? 'Fit to width' : 'Enlarge text',
          onPressed: state == null ? null : toggleZoom,
          icon: Icon(zoom > 1 ? Icons.fit_screen : Icons.text_increase),
        ),
        if (supportsWakeLock)
          PopupMenuButton<bool>(
            tooltip: 'Terminal options',
            enabled: serviceOpen,
            icon: Icon(
              awake ? Icons.bedtime_off : Icons.more_vert,
              color: awake ? mint : null,
            ),
            onSelected: (enabled) {
              if (serviceOpen) serviceCommand(enabled ? 'acquire' : 'release');
            },
            itemBuilder: (_) => [
              PopupMenuItem(
                value: !awake,
                child: ListTile(
                  contentPadding: EdgeInsets.zero,
                  leading: Icon(awake ? Icons.bedtime : Icons.bedtime_off),
                  title: Text(
                    awake ? 'Release wake lock' : 'Acquire wake lock',
                  ),
                  subtitle: awake
                      ? const Text('Let the CPU sleep again.')
                      : const Text(
                          'Keep the CPU awake with the screen off. Uses more battery.',
                        ),
                ),
              ),
            ],
          ),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    final handle = viewer;
    return TerminalLayout(
      header: header(),
      state: state,
      searching: searching,
      focus: focus,
      send: input,
      action: action,
      copy: copy,
      toggleKeyboard: toggleKeyboard,
      notice: notice,
      child: failure != null
          ? ErrorPanel(failure!, () => attach(selected))
          : handle == null
          ? const Center(child: CircularProgressIndicator())
          : Padding(
              padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 4),
              // Keep the native surface mounted so the OS can restore it.
              // A manual retry recreates only the texture, preserving input.
              child: Stack(
                fit: StackFit.expand,
                children: [
                  surface(handle),
                  if (state?.surfaceError case final String error)
                    ColoredBox(
                      color: canvas,
                      child: ErrorPanel(
                        error,
                        () => setState(() => surfaceGeneration++),
                      ),
                    ),
                ],
              ),
            ),
    );
  }
}

/// Keep the editable client mounted across keyboard and rotation animations.
/// In landscape a keyboard may leave less than two toolbars of usable space.
class TerminalLayout extends StatelessWidget {
  const TerminalLayout({
    super.key,
    required this.header,
    required this.state,
    required this.searching,
    required this.focus,
    required this.send,
    required this.action,
    required this.copy,
    required this.toggleKeyboard,
    this.notice,
    required this.child,
  });

  final PreferredSizeWidget header;
  final native.ViewerState? state;
  final bool searching;
  final FocusNode focus;
  final SendInput send;
  final ValueChanged<native.Action> action;
  final VoidCallback copy;
  final VoidCallback toggleKeyboard;
  final String? notice;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final snapshot = state;
    final media = MediaQuery.of(context);
    final available =
        media.size.height - media.viewInsets.bottom - media.padding.vertical;
    final compact = available < 230 && media.viewInsets.bottom > 0;
    final editing =
        canWrite(snapshot) && snapshot?.reviewing == false && !searching;
    final incoming = snapshot?.input == native.InputMode.incoming;
    final hideHeader = compact && !searching;
    final showOwnership =
        incoming ||
        snapshot?.connected == false ||
        (!compact && snapshot?.reviewing == false);
    return Scaffold(
      appBar: hideHeader ? null : header,
      body: SafeArea(
        top: hideHeader,
        child: Column(
          children: [
            const Divider(),
            Expanded(
              child: Stack(
                fit: StackFit.expand,
                children: [
                  child,
                  // Keep Live, Copy and handoff actions usable after a notice.
                  if (notice case final String message)
                    IgnorePointer(
                      child: Align(
                        alignment: Alignment.topCenter,
                        child: Padding(
                          padding: const EdgeInsets.all(8),
                          child: Semantics(
                            liveRegion: true,
                            child: Material(
                              borderRadius: BorderRadius.circular(10),
                              color: border,
                              child: Padding(
                                padding: const EdgeInsets.symmetric(
                                  horizontal: 12,
                                  vertical: 8,
                                ),
                                child: Text(
                                  message,
                                  maxLines: 2,
                                  overflow: TextOverflow.ellipsis,
                                ),
                              ),
                            ),
                          ),
                        ),
                      ),
                    ),
                ],
              ),
            ),
            if (snapshot != null) ...[
              const Divider(),
              if (snapshot.reviewing && !compact)
                Row(
                  children: [
                    const SizedBox(width: 12),
                    Expanded(
                      child: Text(
                        snapshot.history ?? 'History',
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: const TextStyle(color: muted, fontSize: 12),
                      ),
                    ),
                    if (snapshot.hasSelection)
                      IconButton(
                        tooltip: 'Copy selection',
                        icon: const Icon(Icons.copy, size: 20),
                        onPressed: copy,
                      ),
                    TextButton.icon(
                      onPressed: () => action(native.Action.live),
                      icon: const Icon(Icons.arrow_downward, size: 16),
                      label: const Text('Live'),
                    ),
                  ],
                ),
              if (editing)
                Row(
                  children: [
                    Expanded(
                      child: TerminalKeyboard(
                        key: ValueKey((snapshot.epoch, snapshot.revision)),
                        send: send,
                        focus: focus,
                        compact: compact,
                        shortcuts: !compact || (!incoming && available >= 84),
                      ),
                    ),
                    if (compact && !incoming && available >= 84)
                      IconButton(
                        onPressed: toggleKeyboard,
                        tooltip: 'Hide keyboard',
                        icon: const Icon(Icons.keyboard_hide_outlined),
                      ),
                  ],
                ),
              if (showOwnership)
                OwnershipBar(
                  state: snapshot,
                  action: action,
                  keyboard: toggleKeyboard,
                ),
            ],
          ],
        ),
      ),
    );
  }
}
