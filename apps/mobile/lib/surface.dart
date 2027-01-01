import 'dart:io';

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';

import 'src/rust/api.dart' as native;
import 'theme.dart';

/// The texture id is the only image-related value returned through Dart.
class TerminalSurface extends StatefulWidget {
  const TerminalSurface({super.key, required this.viewer, required this.name});
  final native.Viewer viewer;
  final String name;

  @override
  State<TerminalSurface> createState() => _TerminalSurfaceState();
}

class _TerminalSurfaceState extends State<TerminalSurface> {
  static const channel = MethodChannel('ai.tokn.ctl/terminal');
  late final int id;
  (int, int)? size;
  int? texture;
  String? error;

  @override
  void initState() {
    super.initState();
    id = widget.viewer.id();
  }

  @override
  void dispose() {
    if (Platform.isAndroid && size != null) {
      channel.invokeMethod<void>('dispose', {'id': id});
    }
    super.dispose();
  }

  void resize((int, int) next) {
    if (next == size) return;
    size = next;
    WidgetsBinding.instance.addPostFrameCallback((_) async {
      if (!mounted || next != size) return;
      try {
        final (width, height) = next;
        if (Platform.isAndroid) {
          final result = await channel.invokeMethod<int>('resize', {
            'id': id,
            'width': width,
            'height': height,
          });
          if (!mounted || next != size) return;
          if (texture != result) setState(() => texture = result);
        }
        widget.viewer.resize(width: width, height: height);
      } catch (e) {
        if (mounted) setState(() => error = '$e');
      }
    });
  }

  @override
  Widget build(BuildContext context) {
    final dpr = MediaQuery.devicePixelRatioOf(context);
    return LayoutBuilder(
      builder: (context, box) {
        if (box.maxHeight < 1 || box.maxWidth < 1) {
          return const SizedBox.shrink();
        }
        resize(((box.maxWidth * dpr).round(), (box.maxHeight * dpr).round()));
        if (error != null) {
          return ErrorPanel(
            error!,
            () => setState(() {
              error = null;
              size = null;
            }),
          );
        }
        return Semantics(
          label: 'Terminal for ${widget.name}',
          child: Platform.isIOS
              ? UiKitView(
                  viewType: channel.name,
                  creationParams: id,
                  creationParamsCodec: const StandardMessageCodec(),
                )
              : texture == null
              ? const Center(child: CircularProgressIndicator())
              : Texture(textureId: texture!, filterQuality: FilterQuality.none),
        );
      },
    );
  }
}
