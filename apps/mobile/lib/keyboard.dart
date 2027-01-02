import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';

import 'src/rust/api.dart' as native;
import 'theme.dart';

typedef SendInput = void Function(String text, {native.Key? key, bool paste});

/// An editable client lets Android and iOS finish composing a character before
/// sending it. The leading sentinel makes a software Backspace observable.
class TerminalKeyboard extends StatefulWidget {
  const TerminalKeyboard({
    super.key,
    required this.send,
    required this.focus,
    this.shortcuts = true,
    this.compact = false,
  });
  final SendInput send;
  final FocusNode focus;
  final bool shortcuts;
  final bool compact;

  @override
  State<TerminalKeyboard> createState() => _TerminalKeyboardState();
}

class _TerminalKeyboardState extends State<TerminalKeyboard> {
  static const sentinel = '\u200b';
  static const initial = TextEditingValue(
    text: sentinel,
    selection: TextSelection.collapsed(offset: 1),
  );
  final field = TextEditingController.fromValue(initial);
  bool ctrl = false;
  bool alt = false;
  String composing = '';
  String committed = '';

  @override
  void initState() {
    super.initState();
    field.addListener(changed);
  }

  @override
  void dispose() {
    field.dispose();
    super.dispose();
  }

  void changed() {
    final value = field.value;
    String content(String text) =>
        text.startsWith(sentinel) ? text.substring(1) : text;
    final text = content(value.text);
    if (value.isComposingRangeValid && !value.composing.isCollapsed) {
      // Some IMEs commit a candidate and start composing the next syllable
      // in one edit. Leave the editing buffer intact until composition ends.
      final prefix = content(value.composing.textBefore(value.text));
      if (prefix.startsWith(committed) && prefix != committed) {
        typed(prefix.substring(committed.length));
        committed = prefix;
      }
      final pending = content(value.composing.textInside(value.text));
      if (pending != composing) setState(() => composing = pending);
      return;
    }
    final wasComposing = composing.isNotEmpty;
    final remaining = text.startsWith(committed)
        ? text.substring(committed.length)
        : text;
    committed = '';
    if (wasComposing) setState(() => composing = '');
    if (value == initial) return;
    field.value = initial;
    // EditableText clears its composing range on blur. That is not a commit.
    if (!widget.focus.hasFocus) return;
    if (value.text.isEmpty && !wasComposing) {
      special(native.Key.backspace);
    } else if (remaining.isNotEmpty) {
      typed(remaining);
    }
  }

  void clearModifiers() {
    if (ctrl || alt) {
      setState(() {
        ctrl = false;
        alt = false;
      });
    }
  }

  void typed(String text, {bool control = false, bool meta = false}) {
    if ((ctrl || control) && text.length == 1) {
      final c = text.toUpperCase().codeUnitAt(0);
      if (c == 32 || (c >= 64 && c <= 95)) text = String.fromCharCode(c & 31);
    }
    if (alt || meta) text = '\x1b$text';
    widget.send(text);
    clearModifiers();
  }

  void special(native.Key key) {
    if (alt) widget.send('\x1b');
    widget.send('', key: key);
    clearModifiers();
  }

  KeyEventResult hardware(FocusNode _, KeyEvent event) {
    if (event is KeyUpEvent || composing.isNotEmpty) {
      return KeyEventResult.ignored;
    }
    final keyboard = HardwareKeyboard.instance;
    final key = _keys[event.logicalKey];
    if (key != null) {
      special(key);
      return KeyEventResult.handled;
    }
    if (keyboard.isControlPressed || keyboard.isAltPressed || ctrl || alt) {
      final text = event.logicalKey.keyLabel;
      if (text.length == 1) {
        typed(
          text.toLowerCase(),
          control: keyboard.isControlPressed,
          meta: keyboard.isAltPressed,
        );
        return KeyEventResult.handled;
      }
    }
    return KeyEventResult.ignored;
  }

  static final _keys = {
    LogicalKeyboardKey.arrowLeft: native.Key.left,
    LogicalKeyboardKey.arrowRight: native.Key.right,
    LogicalKeyboardKey.arrowUp: native.Key.up,
    LogicalKeyboardKey.arrowDown: native.Key.down,
    LogicalKeyboardKey.escape: native.Key.esc,
    LogicalKeyboardKey.tab: native.Key.tab,
    LogicalKeyboardKey.enter: native.Key.enter,
    LogicalKeyboardKey.numpadEnter: native.Key.enter,
    LogicalKeyboardKey.home: native.Key.home,
    LogicalKeyboardKey.end: native.Key.end,
    LogicalKeyboardKey.pageUp: native.Key.pageUp,
    LogicalKeyboardKey.pageDown: native.Key.pageDown,
    LogicalKeyboardKey.backspace: native.Key.backspace,
    LogicalKeyboardKey.delete: native.Key.delete,
  };

  Widget shortcut(
    String label,
    VoidCallback onPressed, {
    bool active = false,
    IconData? icon,
  }) {
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 2),
      child: TextButton(
        style: TextButton.styleFrom(
          minimumSize: const Size(42, 38),
          padding: const EdgeInsets.symmetric(horizontal: 9),
          foregroundColor: active ? canvas : Colors.white,
          backgroundColor: active ? mint : panel,
          shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(8)),
        ),
        onPressed: () {
          widget.focus.requestFocus();
          onPressed();
        },
        child: icon == null
            ? Text(label)
            : Icon(icon, size: 20, semanticLabel: label),
      ),
    );
  }

  @override
  Widget build(BuildContext context) => Column(
    mainAxisSize: MainAxisSize.min,
    children: [
      // Exclude the sentinel from accessibility. Keep a real text input
      // connection even when the terminal is displayed by a native view.
      ExcludeSemantics(
        child: SizedBox(
          height: 1,
          child: Focus(
            onKeyEvent: hardware,
            child: TextField(
              focusNode: widget.focus,
              controller: field,
              autocorrect: false,
              // Android's NO_SUGGESTIONS disables Chinese IMEs on Gboard.
              enableSuggestions: true,
              enableIMEPersonalizedLearning: false,
              enableInteractiveSelection: false,
              smartDashesType: SmartDashesType.disabled,
              smartQuotesType: SmartQuotesType.disabled,
              decoration: const InputDecoration.collapsed(hintText: ''),
              showCursor: false,
              style: const TextStyle(color: Colors.transparent, fontSize: 1),
              textInputAction: TextInputAction.send,
              onEditingComplete: () {},
              onSubmitted: (_) {
                if (composing.isEmpty) special(native.Key.enter);
              },
            ),
          ),
        ),
      ),
      if (composing.isNotEmpty)
        Padding(
          padding: const EdgeInsets.only(top: 4),
          child: Text(
            composing,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: const TextStyle(color: mint),
          ),
        ),
      if (widget.shortcuts && (!widget.compact || composing.isEmpty))
        SingleChildScrollView(
          scrollDirection: Axis.horizontal,
          child: Row(
            children: [
              shortcut('Esc', () => special(native.Key.esc)),
              shortcut(
                'Ctrl',
                () => setState(() => ctrl = !ctrl),
                active: ctrl,
              ),
              shortcut('Alt', () => setState(() => alt = !alt), active: alt),
              shortcut('Tab', () => special(native.Key.tab)),
              shortcut(
                'Left',
                () => special(native.Key.left),
                icon: Icons.arrow_back,
              ),
              shortcut(
                'Up',
                () => special(native.Key.up),
                icon: Icons.arrow_upward,
              ),
              shortcut(
                'Down',
                () => special(native.Key.down),
                icon: Icons.arrow_downward,
              ),
              shortcut(
                'Right',
                () => special(native.Key.right),
                icon: Icons.arrow_forward,
              ),
              shortcut('Home', () => special(native.Key.home)),
              shortcut('End', () => special(native.Key.end)),
              shortcut('PgUp', () => special(native.Key.pageUp)),
              shortcut('PgDn', () => special(native.Key.pageDown)),
            ],
          ),
        ),
    ],
  );
}
