import 'dart:convert';

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';

import 'sessions.dart';
import 'src/rust/api.dart' as native;
import 'theme.dart';

/// Only connection metadata and the explicitly verified public key are saved.
class Profile {
  const Profile({
    required this.host,
    required this.port,
    required this.user,
    required this.windows,
    required this.keyAuth,
    required this.fingerprint,
  });

  final String host;
  final int port;
  final String user;
  final bool windows;
  final bool keyAuth;
  final String fingerprint;

  String get endpoint {
    final address = host.contains(':') ? '[$host]' : host;
    return port == 22 ? address : '$address:$port';
  }

  bool sameHost(String address, int number) =>
      host.toLowerCase() == address.toLowerCase() && port == number;

  Map<String, Object> toJson() => {
    'host': host,
    'port': port,
    'user': user,
    'windows': windows,
    'keyAuth': keyAuth,
    'fingerprint': fingerprint,
  };

  factory Profile.decode(String raw) {
    final data = jsonDecode(raw) as Map<String, dynamic>;
    return Profile(
      host: data['host'],
      port: data['port'],
      user: data['user'],
      windows: data['windows'],
      keyAuth: data['keyAuth'],
      fingerprint: data['fingerprint'],
    );
  }
}

class ProfileStore {
  static const _store = MethodChannel('ai.tokn.ctl/hosts');
  static Future<List<Profile>> load() async {
    final rows = await _store.invokeMethod<String>('load');
    if (rows == null) return [];
    return (jsonDecode(rows) as List)
        .cast<String>()
        .map(Profile.decode)
        .toList();
  }

  static Future<void> save(List<Profile> entries) => _store.invokeMethod<void>(
    'save',
    jsonEncode(entries.map((p) => jsonEncode(p.toJson())).toList()),
  );
}

class HostsPage extends StatefulWidget {
  const HostsPage({super.key, required this.saved});
  final List<Profile> saved;

  @override
  State<HostsPage> createState() => _HostsPageState();
}

class _HostsPageState extends State<HostsPage> {
  late List<Profile> hosts = List.of(widget.saved);
  Profile? selected;
  bool adding = false;

  Future<void> _forget(Profile item) async {
    final forget = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Forget connection?'),
        content: Text(
          'Remove ${item.user}@${item.endpoint} and its saved host key from this device?',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: const Text('Cancel'),
          ),
          TextButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('Forget', style: TextStyle(color: danger)),
          ),
        ],
      ),
    );
    if (forget != true) return;
    final next = [...hosts]..remove(item);
    await ProfileStore.save(next);
    if (mounted) setState(() => hosts = next);
  }

  Future<void> _connected(
    Profile profile,
    native.Host host,
    List<native.Session> sessions,
  ) async {
    try {
      final next = [
        profile,
        ...hosts.where(
          (p) =>
              !p.sameHost(profile.host, profile.port) || p.user != profile.user,
        ),
      ];
      await ProfileStore.save(next);
      if (!mounted) return;
      setState(() {
        hosts = next;
        adding = false;
        selected = null;
      });
      await Navigator.of(context).push(
        MaterialPageRoute<void>(
          builder: (_) => SessionsPage(
            host: host,
            address: '${profile.user}@${profile.endpoint}',
            initial: sessions,
          ),
        ),
      );
    } finally {
      await host.disconnect();
      host.dispose();
    }
  }

  @override
  Widget build(BuildContext context) {
    final form = hosts.isEmpty || adding || selected != null;
    final back = form && hosts.isNotEmpty;
    void cancel() => setState(() {
      adding = false;
      selected = null;
    });
    return PopScope(
      canPop: !back,
      onPopInvokedWithResult: (popped, _) {
        if (!popped && back) cancel();
      },
      child: Scaffold(
        appBar: AppBar(
          title: const Mark(),
          leading: back ? BackButton(onPressed: cancel) : null,
          actions: [
            if (!form)
              IconButton(
                tooltip: 'Add host',
                onPressed: () => setState(() => adding = true),
                icon: const Icon(Icons.add),
              ),
          ],
        ),
        body: SafeArea(
          top: false,
          child: Center(
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 580),
              child: form
                  ? ConnectForm(
                      key: ValueKey(selected),
                      saved: hosts,
                      selected: selected,
                      onConnected: _connected,
                    )
                  : ListView(
                      padding: const EdgeInsets.all(20),
                      children: [
                        const Text(
                          'Hosts',
                          style: TextStyle(
                            fontSize: 32,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                        const SizedBox(height: 22),
                        for (final host in hosts) ...[
                          ListTile(
                            shape: RoundedRectangleBorder(
                              borderRadius: BorderRadius.circular(14),
                            ),
                            tileColor: panel,
                            leading: const Icon(
                              Icons.dns_outlined,
                              color: mint,
                            ),
                            title: Text(
                              host.endpoint,
                              overflow: TextOverflow.ellipsis,
                            ),
                            subtitle: Text(
                              host.user,
                              style: const TextStyle(color: muted),
                            ),
                            onTap: () => setState(() => selected = host),
                            trailing: IconButton(
                              tooltip: 'Forget host',
                              icon: const Icon(
                                Icons.delete_outline,
                                size: 20,
                                color: muted,
                              ),
                              onPressed: () => _forget(host),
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

class ConnectForm extends StatefulWidget {
  const ConnectForm({
    super.key,
    required this.saved,
    required this.selected,
    required this.onConnected,
  });
  final List<Profile> saved;
  final Profile? selected;
  final Future<void> Function(Profile, native.Host, List<native.Session>)
  onConnected;

  @override
  State<ConnectForm> createState() => _ConnectFormState();
}

class _ConnectFormState extends State<ConnectForm> {
  final form = GlobalKey<FormState>();
  late final host = TextEditingController(text: widget.selected?.host);
  late final user = TextEditingController(text: widget.selected?.user);
  late final port = TextEditingController(
    text: '${widget.selected?.port ?? 22}',
  );
  final password = TextEditingController();
  final privateKey = TextEditingController();
  late bool windows = widget.selected?.windows ?? false;
  late bool keyAuth = widget.selected?.keyAuth ?? false;
  bool working = false;
  String? failure;

  @override
  void dispose() {
    for (final field in [host, user, port, password, privateKey]) {
      field.dispose();
    }
    super.dispose();
  }

  Future<bool> _trust(String server, String fingerprint) async {
    if (!mounted) return false;
    return await showDialog<bool>(
          context: context,
          builder: (context) => AlertDialog(
            title: const Text('Verify SSH host key'),
            content: SingleChildScrollView(
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    'Compare this fingerprint with the one from $server before trusting it.',
                  ),
                  const SizedBox(height: 16),
                  SelectableText(
                    fingerprint,
                    style: const TextStyle(
                      color: mint,
                      fontFamily: 'monospace',
                    ),
                  ),
                ],
              ),
            ),
            actions: [
              TextButton(
                onPressed: () => Navigator.pop(context),
                child: const Text('Cancel'),
              ),
              FilledButton(
                onPressed: () => Navigator.pop(context, true),
                child: const Text('Trust key'),
              ),
            ],
          ),
        ) ??
        false;
  }

  Future<void> connect() async {
    if (working || !form.currentState!.validate()) return;
    if (keyAuth && privateKey.text.isEmpty) {
      setState(() => failure = 'Paste your private key first');
      return;
    }
    FocusScope.of(context).unfocus();
    final address = host.text.trim();
    final login = user.text.trim();
    final number = int.parse(port.text);
    setState(() {
      working = true;
      failure = null;
    });
    native.Host? connection;
    try {
      final known = widget.saved
          .where((p) => p.sameHost(address, number))
          .firstOrNull;
      final fingerprint =
          known?.fingerprint ??
          await native.hostFingerprint(host: address, port: number);
      if (!mounted) return;
      if (known == null && !await _trust('$address:$number', fingerprint)) {
        return;
      }
      if (!mounted) return;
      final profile = Profile(
        host: address,
        port: number,
        user: login,
        windows: windows,
        keyAuth: keyAuth,
        fingerprint: fingerprint,
      );
      connection = await native.openHost(
        host: address,
        user: login,
        port: number,
        windows: windows,
        fingerprint: fingerprint,
        password: password.text,
        privateKey: keyAuth ? privateKey.text.trim() : null,
      );
      if (!mounted) return;
      final sessions = await connection.sessions();
      if (!mounted) return;
      password.clear();
      privateKey.clear();
      final verified = connection;
      connection = null;
      await widget.onConnected(profile, verified, sessions);
    } catch (error) {
      if (mounted) setState(() => failure = '$error');
    } finally {
      if (connection != null) {
        await connection.disconnect();
        connection.dispose();
      }
      if (mounted) setState(() => working = false);
    }
  }

  @override
  Widget build(BuildContext context) => AutofillGroup(
    onDisposeAction: AutofillContextAction.cancel,
    child: Form(
      key: form,
      child: ListView(
        padding: const EdgeInsets.fromLTRB(22, 22, 22, 24),
        keyboardDismissBehavior: ScrollViewKeyboardDismissBehavior.onDrag,
        children: [
          const Text(
            'Connect to a host',
            style: TextStyle(
              fontSize: 30,
              fontWeight: FontWeight.w600,
              letterSpacing: -0.6,
            ),
          ),
          const SizedBox(height: 8),
          const Text(
            'Open your ctmux sessions over SSH.',
            style: TextStyle(color: muted, fontSize: 15),
          ),
          const SizedBox(height: 30),
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Expanded(
                child: TextFormField(
                  controller: host,
                  enabled: !working,
                  autocorrect: false,
                  enableSuggestions: false,
                  keyboardType: TextInputType.url,
                  textInputAction: TextInputAction.next,
                  decoration: const InputDecoration(
                    labelText: 'Host or IP',
                    hintText: 'server.local',
                  ),
                  validator: (s) =>
                      s!.trim().isEmpty || s.contains(RegExp(r'[\s@/]'))
                      ? 'Enter a hostname'
                      : null,
                ),
              ),
              const SizedBox(width: 10),
              SizedBox(
                width: 86,
                child: TextFormField(
                  controller: port,
                  enabled: !working,
                  keyboardType: TextInputType.number,
                  textInputAction: TextInputAction.next,
                  inputFormatters: [
                    FilteringTextInputFormatter.digitsOnly,
                    LengthLimitingTextInputFormatter(5),
                  ],
                  decoration: const InputDecoration(labelText: 'Port'),
                  validator: (s) {
                    final n = int.tryParse(s!);
                    return n == null || n < 1 || n > 65535 ? 'Invalid' : null;
                  },
                ),
              ),
            ],
          ),
          const SizedBox(height: 16),
          TextFormField(
            controller: user,
            enabled: !working,
            autocorrect: false,
            enableSuggestions: false,
            textInputAction: TextInputAction.next,
            decoration: const InputDecoration(labelText: 'Username'),
            validator: (s) =>
                s!.trim().isEmpty ? 'Enter your SSH username' : null,
          ),
          const SizedBox(height: 22),
          SegmentedButton<bool>(
            segments: const [
              ButtonSegment(
                value: false,
                icon: Icon(Icons.lock_outline, size: 18),
                label: Text('Password'),
              ),
              ButtonSegment(
                value: true,
                icon: Icon(Icons.key_outlined, size: 18),
                label: Text('SSH key'),
              ),
            ],
            showSelectedIcon: false,
            selected: {keyAuth},
            onSelectionChanged: working
                ? null
                : (value) => setState(() {
                    keyAuth = value.single;
                    password.clear();
                    privateKey.clear();
                    failure = null;
                  }),
          ),
          const SizedBox(height: 14),
          if (keyAuth) ...[
            OutlinedButton.icon(
              onPressed: working
                  ? null
                  : () async {
                      final data = await Clipboard.getData(
                        Clipboard.kTextPlain,
                      );
                      if (!mounted) return;
                      setState(() {
                        privateKey.text = data?.text?.trim() ?? '';
                        failure = privateKey.text.isEmpty
                            ? 'No key on the clipboard'
                            : null;
                      });
                    },
              icon: Icon(
                privateKey.text.isEmpty
                    ? Icons.content_paste
                    : Icons.check_circle_outline,
              ),
              label: Text(
                privateKey.text.isEmpty
                    ? 'Paste private key'
                    : 'Key added · Replace',
              ),
            ),
            const SizedBox(height: 16),
          ],
          TextFormField(
            controller: password,
            enabled: !working,
            obscureText: true,
            enableSuggestions: false,
            autocorrect: false,
            enableIMEPersonalizedLearning: false,
            decoration: InputDecoration(
              labelText: keyAuth ? 'Passphrase (optional)' : 'Password',
            ),
            validator: (s) =>
                !keyAuth && s!.isEmpty ? 'Enter your SSH password' : null,
            onFieldSubmitted: (_) => connect(),
          ),
          const SizedBox(height: 12),
          SwitchListTile.adaptive(
            contentPadding: EdgeInsets.zero,
            title: const Text('Windows host', style: TextStyle(fontSize: 15)),
            value: windows,
            onChanged: working ? null : (v) => setState(() => windows = v),
          ),
          if (failure != null)
            Padding(
              padding: const EdgeInsets.only(bottom: 16),
              child: SelectableText(
                failure!,
                style: const TextStyle(color: danger),
              ),
            ),
          const SizedBox(height: 12),
          FilledButton.icon(
            onPressed: working ? null : connect,
            icon: working
                ? const SizedBox.square(
                    dimension: 18,
                    child: CircularProgressIndicator(strokeWidth: 2),
                  )
                : const Icon(Icons.arrow_forward),
            label: Text(working ? 'Connecting…' : 'Connect'),
          ),
          const SizedBox(height: 16),
          const Text(
            'Requires ctl-agent on the host. Credentials stay in memory for this connection.',
            style: TextStyle(fontSize: 13, color: muted, height: 1.45),
          ),
        ],
      ),
    ),
  );
}
