import 'dart:async';

import 'package:ctl_mobile/main.dart';
import 'package:ctl_mobile/src/rust/api.dart' as native;
import 'package:ctl_mobile/surface.dart';
import 'package:ctl_mobile/terminal.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

const _session = native.Session(
  id: 'session',
  name: 'mobile-shell',
  running: true,
  root: native.Terminal(id: 'root', name: 'root', columns: 80, rows: 24),
);
const _service = MethodChannel('ai.tokn.ctl/terminal-service');

class _Host extends Fake implements native.Host {
  final viewer = _Viewer();
  var attaches = 0;

  @override
  Future<native.Viewer> attach({required native.Terminal terminal}) async {
    attaches++;
    return viewer;
  }

  @override
  Future<List<native.Terminal>> terminals({required String sessionId}) async =>
      [_session.root];
}

class _Viewer extends Fake implements native.Viewer {
  final updates = StreamController<native.ViewerState>.broadcast();
  final inputLog = <(int, BigInt, String)>[];
  var closes = 0;

  @override
  int id() => 1;

  @override
  void resize({required int width, required int height}) {}

  @override
  void gesture({
    required double dx,
    required double dy,
    required double scale,
  }) {}

  @override
  void action({
    required native.Action action,
    required int epoch,
    BigInt? requestId,
  }) {}

  @override
  void close() => closes++;

  @override
  void dispose() {}

  @override
  Stream<native.ViewerState> states() => updates.stream;

  @override
  void input({
    required int epoch,
    required BigInt revision,
    required String text,
    native.Key? key,
    required bool paste,
  }) => inputLog.add((epoch, revision, text));

  void report({
    bool connected = true,
    bool owner = true,
    int revision = 2,
    String? surfaceError,
  }) {
    updates.add(
      native.ViewerState(
        connected: connected,
        ended: false,
        input: owner ? native.InputMode.owner : native.InputMode.watch,
        remainingMs: 0,
        revision: BigInt.from(revision),
        epoch: 7,
        surfaceError: surfaceError,
        reviewing: false,
        hasSelection: false,
      ),
    );
  }
}

Future<_Host> _open(WidgetTester tester) async {
  final host = _Host();
  addTearDown(() async {
    if (!host.viewer.updates.isClosed) await host.viewer.updates.close();
  });
  await tester.pumpWidget(
    CtlApp(
      home: TerminalPage(host: host, session: _session),
    ),
  );
  await tester.pump();
  host.viewer.report();
  await tester.pump();
  await tester.pump();
  expect(find.text('You have input'), findsOneWidget);
  return host;
}

Future<void> _switchApps(WidgetTester tester, [VoidCallback? whileAway]) async {
  final change = tester.binding.handleAppLifecycleStateChanged;
  change(AppLifecycleState.inactive);
  change(AppLifecycleState.hidden);
  change(AppLifecycleState.paused);
  whileAway?.call();
  change(AppLifecycleState.hidden);
  change(AppLifecycleState.inactive);
  change(AppLifecycleState.resumed);
  await tester.pump();
  await tester.pump();
}

void main() {
  final commands = <String>[];
  setUp(() {
    commands.clear();
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(_service, (call) async {
          commands.add(call.method);
          return null;
        });
  });

  testWidgets('app switching preserves the viewer, zoom and input lease', (
    tester,
  ) async {
    final host = await _open(tester);
    await tester.tap(find.byTooltip('Enlarge text'));
    await tester.pump();
    await _switchApps(tester);
    expect(commands, ['open']);
    expect(host.attaches, 1);
    expect(host.viewer.closes, 0);
    expect(find.byTooltip('Fit to width'), findsOneWidget);
    expect(find.text('You have input'), findsOneWidget);
    await tester.enterText(find.byType(TextField), '你好');
    expect(host.viewer.inputLog, [(7, BigInt.two, '你好')]);
    tester.testTextInput.updateEditingValue(
      const TextEditingValue(
        text: '\u200bni',
        composing: TextRange(start: 1, end: 3),
        selection: TextSelection.collapsed(offset: 3),
      ),
    );
    await tester.pump();
    await _switchApps(tester, () => host.viewer.report(owner: false));
    expect(find.text('Watching'), findsOneWidget);
    expect(find.byType(TextField), findsNothing);
    expect(host.viewer.inputLog, [(7, BigInt.two, '你好')]);
    expect(host.attaches, 1);
    await tester.pumpWidget(const SizedBox.shrink());
    expect(host.viewer.closes, 1);
    expect(commands, ['open', 'close']);
  });

  testWidgets('a lost surface can retry without replacing the input owner', (
    tester,
  ) async {
    final host = await _open(tester);
    final surface = find.byType(TerminalSurface);
    final before = tester.state(surface);
    await _switchApps(tester, () => host.viewer.report(surfaceError: 'Lost'));
    expect(tester.state(surface), same(before));
    expect(find.text('Lost'), findsOneWidget);
    expect(find.byType(TextField), findsNothing);
    await tester.tap(find.text('Retry'));
    await tester.pump();
    expect(tester.state(surface), isNot(same(before)));
    host.viewer.report();
    await tester.pump();
    await tester.pump();
    expect(find.text('Lost'), findsNothing);
    expect(host.attaches, 1);
    expect(host.viewer.closes, 0);
    expect(commands, ['open']);
    await tester.enterText(find.byType(TextField), '继续');
    expect(host.viewer.inputLog, [(7, BigInt.two, '继续')]);
  });

  testWidgets('an unexpected end of the viewer stops the service', (
    tester,
  ) async {
    final host = await _open(tester);
    unawaited(host.viewer.updates.close());
    await tester.pump();
    await tester.pump();
    expect(find.text('Terminal connection closed'), findsOneWidget);
    expect(find.byType(TextField), findsNothing);
    expect(commands, ['open', 'close']);
    expect(host.viewer.closes, 1);
  });

  testWidgets('iOS preserves the viewer without the Android service', (
    tester,
  ) async {
    final host = await _open(tester);
    await _switchApps(tester);
    expect(find.byTooltip('Terminal options'), findsNothing);
    expect(host.attaches, 1);
    expect(find.text('You have input'), findsOneWidget);
    expect(commands, isEmpty);
  }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));

  testWidgets('wake lock follows the terminal and notification release', (
    tester,
  ) async {
    final messenger = tester.binding.defaultBinaryMessenger;
    Future<void> changed(bool held) async {
      await messenger.handlePlatformMessage(
        _service.name,
        _service.codec.encodeMethodCall(MethodCall('changed', held)),
        null,
      );
      await tester.pump();
    }

    Future<void> choose(String label) async {
      await tester.tap(find.byTooltip('Terminal options'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      await tester.tap(find.text(label));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
    }

    final host = await _open(tester);
    expect(commands, ['open']);
    await choose('Acquire wake lock');
    await changed(true);
    await _switchApps(tester);
    expect(commands, ['open', 'acquire']);
    await changed(false);
    await choose('Acquire wake lock');
    await changed(true);
    await choose('Release wake lock');
    await changed(false);
    expect(commands, ['open', 'acquire', 'acquire', 'release']);
    await choose('Acquire wake lock');
    await changed(true);
    host.viewer.report(connected: false, owner: false);
    await tester.pump();
    await changed(false);
    expect(commands.last, 'close');
    host.viewer.report();
    await tester.pump();
    expect(commands.last, 'open');
    await choose('Acquire wake lock');
    await changed(true);
    await tester.pumpWidget(const SizedBox.shrink());
    expect(commands.last, 'close');
    expect(commands.where((c) => c == 'close'), hasLength(2));
  });
}
