import 'dart:io';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart'
    show ExternalLibrary;

import 'hosts.dart';
import 'src/rust/frb_generated.dart';
import 'theme.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  try {
    await RustLib.init(
      externalLibrary: Platform.isIOS
          ? ExternalLibrary.process(iKnowHowToUseIt: true)
          : ExternalLibrary.open('libctl_mobile.so'),
    );
    runApp(CtlApp(home: HostsPage(saved: await ProfileStore.load())));
  } catch (error) {
    runApp(
      CtlApp(
        home: Scaffold(
          body: SafeArea(
            child: Center(
              child: Padding(
                padding: const EdgeInsets.all(24),
                child: SelectableText('Could not start ctl.\n\n$error'),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class CtlApp extends StatelessWidget {
  const CtlApp({super.key, required this.home});
  final Widget home;

  @override
  Widget build(BuildContext context) => MaterialApp(
    title: 'ctl',
    debugShowCheckedModeBanner: false,
    theme: ctlTheme(),
    home: home,
  );
}
