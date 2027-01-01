import 'dart:async';
import 'dart:convert';

import 'package:ctl_mobile/hosts.dart';
import 'package:ctl_mobile/main.dart';
import 'package:ctl_mobile/sessions.dart';
import 'package:ctl_mobile/src/rust/api.dart' as native;
import 'package:ctl_mobile/src/rust/frb_generated.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

const _profile = Profile(
  host: 'example.com',
  port: 2222,
  user: 'alice',
  windows: false,
  keyAuth: false,
  fingerprint: 'SHA256:verified',
);

class _Host extends Fake implements native.Host {
  _Host(this.events, this.name);
  final List<String> events;
  final String name;
  bool reject = false;
  late _Host device;

  @override
  Future<List<native.Session>> sessions() async {
    events.add('verify $name');
    if (reject) throw 'Key rejected';
    return [];
  }

  @override
  Future<(native.Host, List<native.Session>)> installDeviceKey({
    required native.DeviceKey key,
  }) async {
    events.add('install');
    return (device, await device.sessions());
  }

  @override
  Future<void> disconnect() async => events.add('disconnect $name');

  @override
  void dispose() {}
}

class _Key extends Fake implements native.DeviceKey {
  _Key(this.device);
  final _Host device;

  @override
  Future<native.Host> openHost({
    required String host,
    required int port,
    required String user,
    required String fingerprint,
    required bool windows,
  }) async => device;

  @override
  Future<String> publicKey() async => 'ecdsa-sha2-nistp256 example ctl-mobile';

  @override
  void dispose() {}
}

class _Api extends Fake implements RustLibApi {
  final events = <String>[];
  late final device = _Host(events, 'device');
  late final bootstrap = _Host(events, 'password')..device = device;

  @override
  Future<String> crateApiHostFingerprint({
    required String host,
    required int port,
  }) async {
    events.add('probe');
    return 'SHA256:other';
  }

  @override
  Future<native.DeviceKey> crateApiDeviceKey({
    required List<int> point,
    required FutureOr<Uint8List> Function(Uint8List) sign,
  }) async => _Key(device);

  @override
  Future<native.Host> crateApiOpenHost({
    required String host,
    required int port,
    required String user,
    required String fingerprint,
    required String password,
    String? privateKey,
    required bool windows,
  }) async => bootstrap;
}

void main() {
  late _Api api;
  late List<Profile> saved;
  late List<String> scopes;
  final binding = TestWidgetsFlutterBinding.ensureInitialized();
  final messenger = binding.defaultBinaryMessenger;
  const keys = MethodChannel('ai.tokn.ctl/device-keys');
  const store = MethodChannel('ai.tokn.ctl/hosts');

  setUp(() {
    api = _Api();
    RustLib.initMock(api: api);
    saved = [];
    scopes = [];
    messenger.setMockMethodCallHandler(keys, (call) async {
      api.events.add(call.method);
      scopes.add(call.arguments['scope']);
      return call.method == 'delete' ? null : Uint8List(65);
    });
    messenger.setMockMethodCallHandler(store, (call) async {
      expect(call.method, 'save');
      expect(call.arguments, isNot(contains('test-secret')));
      api.events.add('save');
      saved = (jsonDecode(call.arguments) as List)
          .cast<String>()
          .map(Profile.decode)
          .toList();
      return null;
    });
  });
  tearDown(() {
    messenger.setMockMethodCallHandler(keys, null);
    messenger.setMockMethodCallHandler(store, null);
    RustLib.dispose();
  });

  Future<void> show(WidgetTester tester, Profile profile) async {
    tester.view.physicalSize = const Size(390, 820);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    await tester.pumpWidget(CtlApp(home: HostsPage(saved: [profile])));
    await tester.tap(find.text(profile.endpoint));
    await tester.pumpAndSettle();
  }

  Future<void> tap(WidgetTester tester, String text) async {
    await tester.ensureVisible(find.text(text));
    await tester.tap(find.text(text));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 500));
  }

  Future<void> setup(WidgetTester tester) async {
    await show(tester, _profile);
    await tester.enterText(find.byType(TextFormField).last, 'test-secret');
    await tap(tester, 'Set up device key');
    await tap(tester, 'Connect');
    expect(find.textContaining('alice@example.com:2222'), findsOneWidget);
    expect(api.events, ['verify password']);
  }

  testWidgets('setup requires consent and a fresh login before saving', (
    tester,
  ) async {
    await setup(tester);
    await tap(tester, 'Add key');
    expect(api.events, [
      'verify password',
      'create',
      'install',
      'verify device',
      'disconnect password',
      'save',
    ]);
    expect(saved.single.deviceKey, isTrue);
    expect(jsonDecode(scopes.single), [
      'example.com',
      2222,
      'alice',
      'SHA256:verified',
    ]);
    expect(
      tester.widget<SessionsPage>(find.byType(SessionsPage)).host,
      same(api.device),
    );
  });

  testWidgets('skip keeps password login without touching the key store', (
    tester,
  ) async {
    await setup(tester);
    await tap(tester, 'Skip');
    expect(api.events, ['verify password', 'save']);
    expect(saved.single.deviceKey, isFalse);
  });

  testWidgets('failed verification keeps the original session usable', (
    tester,
  ) async {
    api.device.reject = true;
    await setup(tester);
    await tap(tester, 'Add key');
    expect(find.textContaining('Key rejected'), findsOneWidget);
    expect(saved, isEmpty);
    await tap(tester, 'Continue');
    expect(api.events, isNot(contains('disconnect password')));
    expect(saved.single.deviceKey, isFalse);
    expect(
      tester.widget<SessionsPage>(find.byType(SessionsPage)).host,
      same(api.bootstrap),
    );
  });

  testWidgets('saved key login never requests a new key or a password', (
    tester,
  ) async {
    await show(tester, _profile.withDeviceKey());
    expect(find.byType(TextFormField), findsNWidgets(3));
    await tap(tester, 'Connect');
    expect(api.events, ['load', 'verify device', 'save']);
    expect(saved.single.deviceKey, isTrue);
  });

  testWidgets('changing the host requires trust before accessing any key', (
    tester,
  ) async {
    await show(tester, _profile.withDeviceKey());
    await tester.enterText(
      find.byType(TextFormField).first,
      'second.example.com',
    );
    await tester.pump();
    expect(find.text('Create & copy public key'), findsOneWidget);
    await tap(tester, 'Connect');
    expect(find.text('SHA256:other'), findsOneWidget);
    await tap(tester, 'Cancel');
    expect(api.events, ['probe']);
    expect(saved, isEmpty);
  });

  testWidgets('missing key offers recovery without silently creating another', (
    tester,
  ) async {
    messenger.setMockMethodCallHandler(keys, (call) async {
      api.events.add(call.method);
      return null;
    });
    await show(tester, _profile.withDeviceKey());
    await tap(tester, 'Connect');
    expect(api.events, ['load']);
    expect(find.textContaining('No device key'), findsOneWidget);
    expect(find.text('Create & copy public key'), findsOneWidget);
    await tap(tester, 'Password');
    expect(find.text('Set up device key'), findsOneWidget);
  });

  testWidgets(
    'Windows login supports copying only the public key for manual setup',
    (tester) async {
      String? copied;
      messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
        if (call.method == 'Clipboard.setData') copied = call.arguments['text'];
        return null;
      });
      addTearDown(
        () => messenger.setMockMethodCallHandler(SystemChannels.platform, null),
      );
      await show(tester, _profile);
      await tap(tester, 'Windows host');
      expect(find.text('Set up device key'), findsNothing);
      await tap(tester, 'Device key');
      await tester.enterText(find.byType(TextFormField).last, 'bob');
      await tap(tester, 'Create & copy public key');
      expect(copied, 'ecdsa-sha2-nistp256 example ctl-mobile');
      expect(api.events, ['create']);
      expect(jsonDecode(scopes.single), [
        'example.com',
        2222,
        'bob',
        'SHA256:verified',
      ]);
      expect(saved, isEmpty);
    },
  );

  testWidgets('forget deletes only the selected login key after confirmation', (
    tester,
  ) async {
    await tester.pumpWidget(
      CtlApp(home: HostsPage(saved: [_profile.withDeviceKey()])),
    );
    await tester.tap(find.byTooltip('Forget host'));
    await tester.pumpAndSettle();
    expect(api.events, isEmpty);
    await tap(tester, 'Forget');
    expect(api.events, ['delete', 'save']);
    expect(jsonDecode(scopes.single), [
      'example.com',
      2222,
      'alice',
      'SHA256:verified',
    ]);
    expect(saved, isEmpty);
  });
}
