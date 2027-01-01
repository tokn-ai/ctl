import 'package:material_ui/material_ui.dart';

const canvas = Color(0xff0f1218);
const panel = Color(0xff191e27);
const muted = Color(0xff9caabd);
const mint = Color(0xff73e5c0);
const border = Color(0xff303948);
const danger = Color(0xffffa4a1);

ThemeData ctlTheme() {
  const colors = ColorScheme.dark(
    primary: mint,
    onPrimary: Color(0xff042d24),
    secondary: mint,
    surface: panel,
    onSurface: Color(0xffedf2fa),
    outline: border,
    outlineVariant: border,
    error: danger,
  );
  return ThemeData(
    useMaterial3: true,
    colorScheme: colors,
    scaffoldBackgroundColor: canvas,
    appBarTheme: const AppBarTheme(
      backgroundColor: canvas,
      surfaceTintColor: Colors.transparent,
      centerTitle: false,
      titleTextStyle: TextStyle(fontSize: 19, fontWeight: FontWeight.w600),
    ),
    dividerColor: border,
    dividerTheme: const DividerThemeData(color: border, thickness: 1, space: 1),
    snackBarTheme: const SnackBarThemeData(
      backgroundColor: Color(0xff303948),
      contentTextStyle: TextStyle(color: Colors.white),
      behavior: SnackBarBehavior.floating,
    ),
    inputDecorationTheme: InputDecorationTheme(
      filled: true,
      fillColor: panel,
      labelStyle: const TextStyle(color: muted),
      hintStyle: const TextStyle(color: Color(0xff748397)),
      border: OutlineInputBorder(borderRadius: BorderRadius.circular(12)),
      enabledBorder: OutlineInputBorder(
        borderRadius: BorderRadius.circular(12),
        borderSide: const BorderSide(color: border),
      ),
    ),
    filledButtonTheme: FilledButtonThemeData(
      style: FilledButton.styleFrom(
        minimumSize: const Size(40, 46),
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(12)),
        textStyle: const TextStyle(fontSize: 15, fontWeight: FontWeight.w600),
      ),
    ),
  );
}

class Mark extends StatelessWidget {
  const Mark({super.key});

  @override
  Widget build(BuildContext context) => const Row(
    mainAxisSize: MainAxisSize.min,
    children: [
      Icon(Icons.terminal_rounded, size: 26, color: mint),
      SizedBox(width: 8),
      Text(
        'ctl',
        style: TextStyle(
          fontWeight: FontWeight.w700,
          fontSize: 23,
          letterSpacing: -0.5,
        ),
      ),
    ],
  );
}

void notify(BuildContext context, Object error) {
  ScaffoldMessenger.of(context)
    ..hideCurrentSnackBar()
    ..showSnackBar(SnackBar(content: Text('$error')));
}

class ErrorPanel extends StatelessWidget {
  const ErrorPanel(this.message, this.retry, {super.key});
  final String message;
  final VoidCallback retry;

  @override
  Widget build(BuildContext context) => Center(
    child: SingleChildScrollView(
      padding: const EdgeInsets.all(26),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          const Icon(Icons.cloud_off_outlined, size: 32, color: muted),
          const SizedBox(height: 16),
          SelectableText(message, textAlign: TextAlign.center),
          const SizedBox(height: 14),
          OutlinedButton.icon(
            onPressed: retry,
            icon: const Icon(Icons.refresh),
            label: const Text('Retry'),
          ),
        ],
      ),
    ),
  );
}
