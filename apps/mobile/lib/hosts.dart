import 'dart:convert';

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';

import 'device_keys.dart';
import 'sessions.dart';
import 'src/rust/api.dart' as native;
import 'theme.dart';

/// Preferences contain connection metadata and the verified host fingerprint.
class Profile {
  const Profile({
    required this.host,
    required this.port,
    required this.user,
    required this.windows,
    required this.keyAuth,
    required this.fingerprint,
    this.deviceKey = false,
  });

  final String host;
  final int port;
  final String user;
  final bool windows;
  final bool keyAuth;
  final String fingerprint;
  final bool deviceKey;

  DeviceKeys get keys => DeviceKeys(host, port, user, fingerprint);

  Profile withDeviceKey() => Profile(
    host: host,
    port: port,
    user: user,
    windows: windows,
    keyAuth: false,
    fingerprint: fingerprint,
    deviceKey: true,
  );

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
    if (deviceKey) 'deviceKey': true,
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
      deviceKey: data['deviceKey'] ?? false,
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
          'Remove ${item.user}@${item.endpoint}, its saved host fingerprint and any device key for this login? '
          'Remove the public key separately on the server to revoke access.',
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
    if (!mounted || forget != true) return;
    try {
      await item.keys.delete();
      final next = [...hosts]..remove(item);
      await ProfileStore.save(next);
      if (mounted) setState(() => hosts = next);
    } catch (error) {
      if (mounted) notify(context, 'Could not forget this connection. $error');
    }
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
                              host.deviceKey
                                  ? '${host.user} · Device key'
                                  : host.user,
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

enum _Auth { password, pasted, device }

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
  late _Auth auth = widget.selected?.deviceKey == true
      ? _Auth.device
      : widget.selected?.keyAuth == true
      ? _Auth.pasted
      : _Auth.password;
  bool setup = false;
  Profile? trusted;
  bool missingKey = false;
  bool working = false;
  String? failure;

  bool get _savedDeviceLogin =>
      !missingKey &&
      widget.saved.any(
        (p) =>
            p.deviceKey &&
            p.sameHost(host.text.trim(), int.tryParse(port.text) ?? 0) &&
            p.user == user.text.trim(),
      );

  void _loginChanged(String _) {
    if (auth == _Auth.device || failure != null || missingKey) {
      setState(() {
        failure = null;
        missingKey = false;
      });
    }
  }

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

  Future<bool> _confirmInstall(Profile profile) async =>
      await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: const Text('Add device key?'),
          content: SingleChildScrollView(
            child: Text(
              '${profile.user}@${profile.endpoint}\n\n'
              'ctl will add this device’s public key to ~/.ssh/authorized_keys '
              'so you can sign in without a password. The private key stays on this device.',
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: const Text('Skip'),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(context, true),
              child: const Text('Add key'),
            ),
          ],
        ),
      ) ??
      false;

  Future<void> _close(native.Host host) async {
    await host.disconnect();
    host.dispose();
  }

  Future<(native.Host, List<native.Session>)?> _install(
    Profile profile,
    native.Host bootstrap,
  ) async {
    if (!await _confirmInstall(profile) || !mounted) return null;
    native.DeviceKey? key;
    try {
      key = await profile.keys.open(create: true);
      if (!mounted) return null;
      return await bootstrap.installDeviceKey(key: key);
    } catch (error) {
      if (!mounted) return null;
      await showDialog<void>(
        context: context,
        builder: (context) => AlertDialog(
          title: const Text('Device key setup incomplete'),
          content: SingleChildScrollView(
            child: Text(
              '$error\n\nThe public key may already be on the host. '
              'You can retry setup with the same key. This session will use your original login.',
            ),
          ),
          actions: [
            FilledButton(
              onPressed: () => Navigator.pop(context),
              child: const Text('Continue'),
            ),
          ],
        ),
      );
      return null;
    } finally {
      key?.dispose();
    }
  }

  Future<void> connect({bool copyPublicKey = false}) async {
    if (working || !form.currentState!.validate()) return;
    if (auth == _Auth.pasted && privateKey.text.isEmpty) {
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
    native.DeviceKey? key;
    try {
      final known = [
        ...widget.saved,
        ?trusted,
      ].where((p) => p.sameHost(address, number)).firstOrNull;
      final fingerprint =
          known?.fingerprint ??
          await native.hostFingerprint(host: address, port: number);
      if (!mounted) return;
      if (known == null && !await _trust('$address:$number', fingerprint)) {
        return;
      }
      if (!mounted) return;
      var profile = Profile(
        host: address,
        port: number,
        user: login,
        windows: windows,
        keyAuth: auth == _Auth.pasted,
        deviceKey: auth == _Auth.device,
        fingerprint: fingerprint,
      );
      trusted = profile;
      if (auth == _Auth.device) {
        key = await profile.keys.open(
          create: copyPublicKey && !_savedDeviceLogin,
        );
        if (!mounted) return;
        if (copyPublicKey) {
          await Clipboard.setData(ClipboardData(text: await key.publicKey()));
          if (mounted) notify(context, 'SSH public key copied');
          return;
        }
        connection = await key.openHost(
          host: address,
          user: login,
          port: number,
          windows: windows,
          fingerprint: fingerprint,
        );
      } else {
        connection = await native.openHost(
          host: address,
          user: login,
          port: number,
          windows: windows,
          fingerprint: fingerprint,
          password: password.text,
          privateKey: auth == _Auth.pasted ? privateKey.text.trim() : null,
        );
      }
      if (!mounted) return;
      var sessions = await connection.sessions();
      if (!mounted) return;
      password.clear();
      privateKey.clear();
      if (auth != _Auth.device && !windows && setup) {
        final installed = await _install(profile, connection);
        if (installed != null) {
          final bootstrap = connection;
          connection = installed.$1;
          sessions = installed.$2;
          profile = profile.withDeviceKey();
          await _close(bootstrap);
        }
      }
      if (!mounted) return;
      final verified = connection;
      connection = null;
      await widget.onConnected(profile, verified, sessions);
    } catch (error) {
      if (mounted) {
        setState(() {
          missingKey = error is MissingDeviceKey;
          failure = error is PlatformException
              ? error.message ?? error.code
              : '$error';
        });
      }
    } finally {
      key?.dispose();
      if (connection != null) await _close(connection);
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
                  onChanged: _loginChanged,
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
                  onChanged: _loginChanged,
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
            onChanged: _loginChanged,
            enabled: !working,
            autocorrect: false,
            enableSuggestions: false,
            textInputAction: TextInputAction.next,
            decoration: const InputDecoration(labelText: 'Username'),
            validator: (s) =>
                s!.trim().isEmpty ? 'Enter your SSH username' : null,
          ),
          const SizedBox(height: 22),
          SegmentedButton<_Auth>(
            segments: const [
              ButtonSegment(value: _Auth.password, label: Text('Password')),
              ButtonSegment(value: _Auth.pasted, label: Text('SSH key')),
              ButtonSegment(value: _Auth.device, label: Text('Device key')),
            ],
            style: const ButtonStyle(
              padding: WidgetStatePropertyAll(
                EdgeInsets.symmetric(horizontal: 4),
              ),
            ),
            showSelectedIcon: false,
            selected: {auth},
            onSelectionChanged: working
                ? null
                : (value) => setState(() {
                    auth = value.single;
                    setup = false;
                    password.clear();
                    privateKey.clear();
                    failure = null;
                  }),
          ),
          const SizedBox(height: 14),
          if (auth == _Auth.pasted) ...[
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
          if (auth == _Auth.device) ...[
            Text(
              _savedDeviceLogin
                  ? 'Sign in with this device’s SSH key. The private key stays on this device.'
                  : windows
                  ? 'Create a key on this device, add its public key to the Windows SSH account, then connect.'
                  : 'Copy your public key to add it manually. For automatic setup, choose Password or SSH key, then Set up device key.',
              style: const TextStyle(fontSize: 14, color: muted, height: 1.45),
            ),
            const SizedBox(height: 12),
            OutlinedButton.icon(
              onPressed: working ? null : () => connect(copyPublicKey: true),
              icon: const Icon(Icons.copy_outlined, size: 18),
              label: Text(
                _savedDeviceLogin
                    ? 'Copy public key'
                    : 'Create & copy public key',
              ),
            ),
          ] else ...[
            TextFormField(
              controller: password,
              enabled: !working,
              obscureText: true,
              enableSuggestions: false,
              autocorrect: false,
              enableIMEPersonalizedLearning: false,
              decoration: InputDecoration(
                labelText: auth == _Auth.pasted
                    ? 'Passphrase (optional)'
                    : 'Password',
              ),
              validator: (s) => auth == _Auth.password && s!.isEmpty
                  ? 'Enter your SSH password'
                  : null,
              onFieldSubmitted: (_) => connect(),
            ),
          ],
          const SizedBox(height: 12),
          Wrap(
            spacing: 10,
            children: [
              if (!windows && auth != _Auth.device)
                FilterChip(
                  label: const Text('Set up device key'),
                  selected: setup,
                  onSelected: working ? null : (v) => setState(() => setup = v),
                ),
              FilterChip(
                label: const Text('Windows host'),
                selected: windows,
                onSelected: working
                    ? null
                    : (v) => setState(() {
                        windows = v;
                        setup = false;
                      }),
              ),
            ],
          ),
          if (setup)
            const Text(
              'After sign-in, use ssh-copy-id to add this device’s public key to the host.',
              style: TextStyle(fontSize: 14, color: muted, height: 1.45),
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
            'Requires ctl-agent on the host. Passwords and pasted keys are never saved.',
            style: TextStyle(fontSize: 13, color: muted, height: 1.45),
          ),
        ],
      ),
    ),
  );
}
