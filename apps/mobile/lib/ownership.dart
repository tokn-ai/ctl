import 'dart:async';

import 'package:material_ui/material_ui.dart';

import 'src/rust/api.dart' as native;
import 'theme.dart';

bool canWrite(native.ViewerState? state) =>
    state?.connected == true &&
    state!.surfaceError == null &&
    (state.input == native.InputMode.owner ||
        state.input == native.InputMode.incoming);

class OwnershipBar extends StatelessWidget {
  const OwnershipBar({
    super.key,
    required this.state,
    required this.action,
    required this.keyboard,
  });
  final native.ViewerState state;
  final ValueChanged<native.Action> action;
  final VoidCallback keyboard;

  @override
  Widget build(BuildContext context) {
    if (!state.connected) {
      return bar(
        state.message ?? (state.ended ? 'Session ended' : 'Disconnected'),
        [
          if (!state.ended &&
              !(state.message?.startsWith('Reconnecting') ?? false))
            button('Retry', native.Action.reconnect),
        ],
      );
    }
    return switch (state.input) {
      native.InputMode.watch => bar('Watching', [
        button('Acquire', native.Action.acquire),
      ]),
      native.InputMode.requesting => bar('Requesting input', [
        button('Cancel', native.Action.cancel),
      ], timer: true),
      native.InputMode.owner => bar('You have input', [
        IconButton(
          onPressed: keyboard,
          icon: const Icon(Icons.keyboard_outlined),
          tooltip: 'Toggle keyboard',
        ),
        button('Release', native.Action.release, primary: false),
      ]),
      native.InputMode.incoming => bar(
        '${state.requester} wants to ${state.request}',
        [
          button('Decline', native.Action.decline, primary: false),
          button('Allow', native.Action.allow),
        ],
        timer: true,
      ),
      native.InputMode.lent => bar('Input lent', [
        button('Reclaim', native.Action.acquire),
      ]),
    };
  }

  Widget button(String text, native.Action value, {bool primary = true}) {
    void press() => action(value);
    return primary
        ? FilledButton(
            onPressed: press,
            style: FilledButton.styleFrom(
              minimumSize: const Size(40, 38),
              padding: const EdgeInsets.symmetric(horizontal: 16),
            ),
            child: Text(text),
          )
        : TextButton(onPressed: press, child: Text(text));
  }

  Widget bar(String text, List<Widget> actions, {bool timer = false}) {
    final incoming = state.input == native.InputMode.incoming;
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 3),
      child: Row(
        children: [
          Icon(
            canWrite(state) ? Icons.edit_outlined : Icons.visibility_outlined,
            size: 18,
            color: canWrite(state) ? mint : muted,
          ),
          const SizedBox(width: 8),
          Expanded(
            child: Text(
              text,
              maxLines: incoming ? 3 : 2,
              overflow: TextOverflow.ellipsis,
              style: const TextStyle(fontSize: 13),
            ),
          ),
          if (timer)
            Countdown(
              key: ValueKey(state.requestId),
              milliseconds: state.remainingMs,
            ),
          ...actions,
        ],
      ),
    );
  }
}

class Countdown extends StatefulWidget {
  const Countdown({super.key, required this.milliseconds});
  final int milliseconds;

  @override
  State<Countdown> createState() => _CountdownState();
}

class _CountdownState extends State<Countdown> {
  final clock = Stopwatch();
  Timer? timer;

  @override
  void initState() {
    super.initState();
    clock.start();
    timer = Timer.periodic(const Duration(milliseconds: 200), (tick) {
      if (clock.elapsedMilliseconds >= widget.milliseconds) tick.cancel();
      setState(() {});
    });
  }

  @override
  void dispose() {
    timer?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final seconds =
        ((widget.milliseconds - clock.elapsedMilliseconds).clamp(
                  0,
                  widget.milliseconds,
                ) /
                1000)
            .ceil();
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 6),
      child: Text('${seconds}s', style: const TextStyle(color: mint)),
    );
  }
}
