import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import 'src/rust/api.dart' as native;
import 'terminal.dart';
import 'theme.dart';

Future<String?> promptSessionName(BuildContext context) {
  var name = '';
  // Match ctmux_core::validate_session_name. Blank requests an automatic name.
  String? validate() {
    if (name.length > 64) return 'Use 64 characters or fewer';
    if (RegExp(r'[^A-Za-z0-9._-]').hasMatch(name)) {
      return 'Use A–Z, a–z, 0–9, dots, dashes or underscores';
    }
    return null;
  }

  return showDialog<String>(
    context: context,
    builder: (context) => StatefulBuilder(
      builder: (context, update) {
        final error = validate();
        void submit() {
          if (validate() == null) Navigator.pop(context, name);
        }

        return AlertDialog(
          scrollable: true,
          title: const Text('New session'),
          content: TextField(
            autofocus: true,
            autocorrect: false,
            maxLength: 64,
            maxLengthEnforcement: MaxLengthEnforcement.none,
            decoration: InputDecoration(
              hintText: 'Name (optional)',
              errorText: error,
              errorMaxLines: 3,
            ),
            onChanged: (v) => update(() => name = v.trim()),
            onSubmitted: (_) => submit(),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: const Text('Cancel'),
            ),
            FilledButton(
              onPressed: error == null ? submit : null,
              child: const Text('Create'),
            ),
          ],
        );
      },
    ),
  );
}

class SessionsPage extends StatefulWidget {
  const SessionsPage({
    super.key,
    required this.host,
    required this.address,
    required this.initial,
  });
  final native.Host host;
  final String address;
  final List<native.Session> initial;

  @override
  State<SessionsPage> createState() => _SessionsPageState();
}

class _SessionsPageState extends State<SessionsPage>
    with WidgetsBindingObserver {
  late List<native.Session> sessions = widget.initial;
  bool loading = false;
  String query = '';
  String? failure;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed &&
        ModalRoute.of(context)?.isCurrent == true) {
      refresh();
    }
  }

  Future<void> refresh() async {
    if (loading) return;
    setState(() {
      loading = true;
      failure = null;
    });
    try {
      final next = await widget.host.sessions();
      if (mounted) setState(() => sessions = next);
    } catch (error) {
      if (mounted) setState(() => failure = '$error');
    } finally {
      if (mounted) setState(() => loading = false);
    }
  }

  Future<void> open(native.Session item) async {
    if (loading) return;
    FocusScope.of(context).unfocus();
    await Navigator.push(
      context,
      MaterialPageRoute<void>(
        builder: (_) => TerminalPage(host: widget.host, session: item),
      ),
    );
    if (mounted) await refresh();
  }

  Future<void> create() async {
    final result = await promptSessionName(context);
    if (result == null || !mounted || loading) return;
    setState(() => loading = true);
    try {
      final session = await widget.host.create(name: result);
      if (!mounted) return;
      setState(() {
        loading = false;
        sessions = [session, ...sessions];
      });
      await open(session);
    } catch (error) {
      if (mounted) notify(context, error);
    } finally {
      if (mounted) setState(() => loading = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final filtered = sessions
        .where((item) => item.name.toLowerCase().contains(query.toLowerCase()))
        .toList();
    final running = sessions.where((item) => item.running).length;
    return Scaffold(
      appBar: AppBar(
        leading: IconButton(
          tooltip: 'Disconnect',
          icon: const Icon(Icons.arrow_back),
          onPressed: () => Navigator.pop(context),
        ),
        title: Row(
          children: [
            Icon(Icons.circle, size: 9, color: failure == null ? mint : danger),
            const SizedBox(width: 10),
            Expanded(
              child: Text(
                widget.address,
                overflow: TextOverflow.ellipsis,
                style: const TextStyle(fontSize: 16),
              ),
            ),
          ],
        ),
        actions: [
          IconButton(
            tooltip: 'Refresh',
            onPressed: loading ? null : refresh,
            icon: const Icon(Icons.refresh),
          ),
        ],
        bottom: PreferredSize(
          preferredSize: const Size.fromHeight(2),
          child: loading
              ? const LinearProgressIndicator(minHeight: 2)
              : const SizedBox(height: 2),
        ),
      ),
      floatingActionButton: FloatingActionButton.extended(
        onPressed: loading ? null : create,
        icon: const Icon(Icons.add),
        label: const Text('New session'),
        backgroundColor: mint,
        foregroundColor: canvas,
      ),
      body: SafeArea(
        top: false,
        child: Center(
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 680),
            child: RefreshIndicator(
              onRefresh: refresh,
              child: ListView(
                physics: const AlwaysScrollableScrollPhysics(),
                padding: const EdgeInsets.fromLTRB(18, 14, 18, 96),
                children: [
                  Row(
                    crossAxisAlignment: CrossAxisAlignment.center,
                    children: [
                      const Expanded(
                        child: Text(
                          'Sessions',
                          style: TextStyle(
                            fontSize: 30,
                            fontWeight: FontWeight.w600,
                            letterSpacing: -0.6,
                          ),
                        ),
                      ),
                      Text(
                        '$running running',
                        style: const TextStyle(color: muted),
                      ),
                    ],
                  ),
                  const SizedBox(height: 20),
                  if (sessions.isNotEmpty) ...[
                    TextField(
                      decoration: const InputDecoration(
                        prefixIcon: Icon(Icons.search),
                        hintText: 'Find a session',
                        isDense: true,
                      ),
                      onChanged: (value) => setState(() => query = value),
                      autocorrect: false,
                    ),
                    const SizedBox(height: 18),
                  ],
                  if (failure != null) ErrorPanel(failure!, refresh),
                  if (filtered.isEmpty && failure == null)
                    Padding(
                      padding: const EdgeInsets.symmetric(vertical: 72),
                      child: Column(
                        children: [
                          const Icon(Icons.terminal, size: 40, color: muted),
                          const SizedBox(height: 18),
                          Text(
                            sessions.isEmpty
                                ? 'No sessions on this host'
                                : 'No matching sessions',
                            style: const TextStyle(color: muted),
                          ),
                        ],
                      ),
                    ),
                  for (final item in filtered) ...[
                    Material(
                      color: panel,
                      borderRadius: BorderRadius.circular(14),
                      clipBehavior: Clip.antiAlias,
                      child: ListTile(
                        enabled: item.running && !loading,
                        contentPadding: const EdgeInsets.symmetric(
                          horizontal: 16,
                          vertical: 7,
                        ),
                        onTap: () => open(item),
                        leading: Icon(
                          Icons.terminal_rounded,
                          color: item.running ? mint : muted,
                        ),
                        title: Text(
                          item.name,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: const TextStyle(fontWeight: FontWeight.w600),
                        ),
                        subtitle: Text(
                          item.running
                              ? [
                                  '${item.root.columns} × ${item.root.rows}',
                                  if (item.viewers != null)
                                    '${item.viewers} viewer${item.viewers == 1 ? '' : 's'}',
                                ].join('   ·   ')
                              : 'Exited',
                          style: const TextStyle(color: muted),
                        ),
                        trailing: item.running
                            ? const Icon(Icons.chevron_right, color: muted)
                            : null,
                      ),
                    ),
                    const SizedBox(height: 10),
                  ],
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}
