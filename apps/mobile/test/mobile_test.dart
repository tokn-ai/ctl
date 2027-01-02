import 'dart:convert';

import 'package:ctl_mobile/hosts.dart';
import 'package:ctl_mobile/keyboard.dart';
import 'package:ctl_mobile/main.dart';
import 'package:ctl_mobile/ownership.dart';
import 'package:ctl_mobile/sessions.dart';
import 'package:ctl_mobile/src/rust/api.dart' as native;
import 'package:ctl_mobile/terminal.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

native.ViewerState status(
  native.InputMode input, {
  bool reviewing = false,
  String? surfaceError,
}) => native.ViewerState(
  connected: true,
  ended: false,
  input: input,
  remainingMs: 5000,
  revision: BigInt.one,
  epoch: 1,
  reviewing: reviewing,
  hasSelection: reviewing,
  surfaceError: surfaceError,
  requester: 'agent',
  request: 'borrow input for 30s',
  requestId: BigInt.two,
);

void main() {
  test('profiles store metadata and the accepted host key only', () {
    const saved = Profile(
      host: '::1',
      port: 2222,
      user: 'alice',
      windows: false,
      keyAuth: true,
      fingerprint: 'SHA256:verified',
    );
    final data = saved.toJson();
    expect(
      data.keys,
      unorderedEquals([
        'host',
        'port',
        'user',
        'windows',
        'keyAuth',
        'fingerprint',
      ]),
    );
    final restored = Profile.decode(jsonEncode(data));
    expect(restored.endpoint, '[::1]:2222');
    expect(restored.sameHost('::1', 2222), isTrue);
    expect(restored.sameHost('::1', 22), isFalse);
    expect(restored.fingerprint, 'SHA256:verified');
  });

  testWidgets('first connection validates before calling SSH', (tester) async {
    await tester.pumpWidget(const CtlApp(home: HostsPage(saved: [])));
    await tester.tap(find.widgetWithText(FilledButton, 'Connect'));
    await tester.pumpAndSettle();
    expect(find.text('Enter a hostname'), findsOneWidget);
    expect(find.text('Enter your SSH username'), findsOneWidget);
    expect(find.text('Enter your SSH password'), findsOneWidget);
    await tester.tap(find.text('SSH key'));
    await tester.pumpAndSettle();
    expect(find.text('Paste private key'), findsOneWidget);
    expect(find.text('Passphrase (optional)'), findsOneWidget);
  });

  testWidgets('session names match ctmux rules and may be left blank', (
    tester,
  ) async {
    await tester.pumpWidget(const CtlApp(home: Scaffold()));
    final context = tester.element(find.byType(Scaffold));
    final creation = promptSessionName(context);
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), 'has spaces');
    await tester.pumpAndSettle();
    expect(find.textContaining('underscores'), findsOneWidget);
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();
    expect(find.text('New session'), findsOneWidget);
    await tester.enterText(find.byType(TextField), 'a' * 65);
    await tester.pumpAndSettle();
    expect(find.text('Use 64 characters or fewer'), findsOneWidget);
    expect(
      tester.widget<FilledButton>(find.byType(FilledButton)).onPressed,
      isNull,
    );
    final valid = 'demo._-'.padRight(64, 'a');
    await tester.enterText(find.byType(TextField), valid);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Create'));
    await tester.pumpAndSettle();
    expect(await creation, valid);
    final automatic = promptSessionName(context);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Create'));
    await tester.pumpAndSettle();
    expect(await automatic, '');
  });

  testWidgets('typing is unavailable until the server grants input', (
    tester,
  ) async {
    final actions = <native.Action>[];
    Future<void> show(native.InputMode mode) => tester.pumpWidget(
      CtlApp(
        home: Scaffold(
          body: OwnershipBar(
            state: status(mode),
            action: actions.add,
            keyboard: () {},
          ),
        ),
      ),
    );
    await show(native.InputMode.watch);
    expect(canWrite(status(native.InputMode.watch)), isFalse);
    await tester.tap(find.text('Acquire'));
    expect(actions.single, native.Action.acquire);
    await show(native.InputMode.requesting);
    expect(canWrite(status(native.InputMode.requesting)), isFalse);
    expect(find.text('5s'), findsOneWidget);
    await tester.pump(const Duration(seconds: 1));
    await tester.tap(find.text('Cancel'));
    expect(actions.last, native.Action.cancel);
    await show(native.InputMode.incoming);
    expect(canWrite(status(native.InputMode.incoming)), isTrue);
    await tester.tap(find.text('Decline'));
    expect(actions.last, native.Action.decline);
    await tester.tap(find.text('Allow'));
    expect(actions.last, native.Action.allow);
    await show(native.InputMode.lent);
    expect(canWrite(status(native.InputMode.lent)), isFalse);
    await tester.tap(find.text('Reclaim'));
    expect(actions.last, native.Action.acquire);
    await show(native.InputMode.owner);
    expect(
      canWrite(status(native.InputMode.owner, surfaceError: 'Surface lost')),
      isFalse,
    );
    await tester.tap(find.text('Release'));
    expect(actions.last, native.Action.release);
  });

  testWidgets('a copy notice leaves selection controls usable', (tester) async {
    final focus = FocusNode();
    addTearDown(focus.dispose);
    final actions = <native.Action>[];
    var copies = 0;
    await tester.pumpWidget(
      CtlApp(
        home: TerminalLayout(
          header: AppBar(title: const Text('mobile-shell')),
          state: status(native.InputMode.owner, reviewing: true),
          searching: false,
          focus: focus,
          send: (text, {key, paste = false}) {},
          action: actions.add,
          copy: () => copies++,
          toggleKeyboard: focus.unfocus,
          notice: 'Copied selection',
          child: const SizedBox.expand(),
        ),
      ),
    );
    expect(find.text('Copied selection'), findsOneWidget);
    expect(find.text('Esc'), findsNothing);
    await tester.tap(find.byTooltip('Copy selection'));
    await tester.tap(find.text('Live'));
    expect(copies, 1);
    expect(actions, [native.Action.live]);
  });

  testWidgets('a landscape IME leaves space for the terminal and handoffs', (
    tester,
  ) async {
    final focus = FocusNode();
    addTearDown(focus.dispose);
    final screen = GlobalKey();
    final actions = <native.Action>[];
    Future<void> show(native.InputMode mode, double keyboard) async {
      await tester.pumpWidget(
        CtlApp(
          home: MediaQuery(
            data: MediaQueryData(
              size: const Size(768, 384),
              padding: const EdgeInsets.only(top: 24),
              viewInsets: EdgeInsets.only(bottom: keyboard),
            ),
            child: TerminalLayout(
              header: AppBar(title: const Text('mobile-shell')),
              state: status(mode),
              searching: false,
              focus: focus,
              send: (text, {key, paste = false}) {},
              action: actions.add,
              copy: () {},
              toggleKeyboard: focus.unfocus,
              child: SizedBox.expand(key: screen),
            ),
          ),
        ),
      );
      await tester.pump();
      expect(tester.takeException(), isNull);
      expect(tester.getSize(find.byKey(screen)).height, greaterThan(30));
    }

    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(768, 384);
    addTearDown(tester.view.reset);
    await show(native.InputMode.owner, 0);
    expect(find.text('You have input'), findsOneWidget);
    focus.requestFocus();
    await show(native.InputMode.owner, 250);
    expect(find.byTooltip('Hide keyboard'), findsOneWidget);
    expect(find.text('Esc'), findsOneWidget);
    expect(focus.hasFocus, isTrue);
    await show(native.InputMode.incoming, 250);
    expect(find.text('Esc'), findsNothing);
    expect(focus.hasFocus, isTrue);
    await tester.tap(find.text('Decline'));
    expect(actions, [native.Action.decline]);
    await show(native.InputMode.owner, 0);
    expect(find.text('Release'), findsOneWidget);
  });

  testWidgets(
    'IME preedit stays local, then commits once and handles Backspace',
    (tester) async {
      final sent = <String>[];
      final focus = FocusNode();
      addTearDown(focus.dispose);
      await tester.pumpWidget(
        CtlApp(
          home: Scaffold(
            body: TerminalKeyboard(
              focus: focus,
              send: (text, {key, paste = false}) => sent.add(key?.name ?? text),
            ),
          ),
        ),
      );
      await tester.showKeyboard(find.byType(TextField));
      final config = tester.testTextInput.setClientArgs!;
      expect(config['enableSuggestions'], isTrue);
      expect(config['autocorrect'], isFalse);
      expect(config['enableIMEPersonalizedLearning'], isFalse);
      tester.testTextInput.updateEditingValue(
        const TextEditingValue(
          text: '\u200bzhong',
          composing: TextRange(start: 1, end: 6),
          selection: TextSelection.collapsed(offset: 6),
        ),
      );
      await tester.pump();
      expect(sent, isEmpty);
      tester.testTextInput.updateEditingValue(
        const TextEditingValue(
          text: '\u200b中',
          selection: TextSelection.collapsed(offset: 2),
        ),
      );
      await tester.pump();
      expect(sent, ['中']);
      tester.testTextInput.updateEditingValue(
        const TextEditingValue(
          text: '',
          selection: TextSelection.collapsed(offset: 0),
        ),
      );
      await tester.pump();
      expect(sent, ['中', 'backspace']);
      await tester.tap(find.text('Ctrl'));
      await tester.pump();
      tester.testTextInput.updateEditingValue(
        const TextEditingValue(
          text: '\u200bc',
          selection: TextSelection.collapsed(offset: 2),
        ),
      );
      await tester.pump();
      expect(sent.last, '\x03');
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
      await tester.pump();
      expect(sent.last, 'up');
    },
  );

  testWidgets(
    'Chinese IME commits each candidate once and can cancel preedit',
    (tester) async {
      final sent = <String>[];
      final focus = FocusNode();
      addTearDown(focus.dispose);
      await tester.pumpWidget(
        CtlApp(
          home: Scaffold(
            body: TerminalKeyboard(
              focus: focus,
              send: (text, {key, paste = false}) => sent.add(key?.name ?? text),
            ),
          ),
        ),
      );
      await tester.showKeyboard(find.byType(TextField));
      Future<void> edit(String text, [int? start]) async {
        tester.testTextInput.updateEditingValue(
          TextEditingValue(
            text: '\u200b$text',
            selection: TextSelection.collapsed(offset: text.length + 1),
            composing: start == null
                ? TextRange.empty
                : TextRange(start: start + 1, end: text.length + 1),
          ),
        );
        await tester.pump();
      }

      await edit('nihao', 0);
      expect(sent, isEmpty);
      await edit('你hao', 1);
      await edit('你hao\'ma', 1);
      expect(sent, ['你']);
      await edit('你好吗？');
      expect(sent, ['你', '好吗？']);
      await edit('zhong', 0);
      await edit('');
      expect(find.text('zhong'), findsNothing);
      await edit('ce', 0);
      focus.unfocus();
      await tester.pump();
      expect(sent, ['你', '好吗？']);
      await tester.showKeyboard(find.byType(TextField));
      await edit('中文输入');
      expect(sent.last, '中文输入');
    },
  );
}
