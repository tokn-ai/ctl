import 'dart:convert';

import 'package:flutter/services.dart';

import 'src/rust/api.dart' as native;

class MissingDeviceKey implements Exception {
  @override
  String toString() =>
      'No device key for this login. Set one up with a password or SSH key, or create and copy a public key.';
}

/// Both platforms hash this stable login identifier inside the key store.
/// Retrying a partial installation uses the same key, even after a restart.
class DeviceKeys {
  DeviceKeys(String host, int port, String user, String fingerprint)
    : _scope = jsonEncode([host.toLowerCase(), port, user, fingerprint]);

  static const _channel = MethodChannel('ai.tokn.ctl/device-keys');
  final String _scope;

  Future<native.DeviceKey> open({bool create = false}) async {
    final point = await _channel.invokeMethod<Uint8List>(
      create ? 'create' : 'load',
      {'scope': _scope},
    );
    if (point == null) throw MissingDeviceKey();
    return native.deviceKey(point: point, sign: _sign);
  }

  Future<Uint8List> _sign(Uint8List message) async {
    try {
      return await _channel.invokeMethod<Uint8List>('sign', {
            'scope': _scope,
            'message': message,
          }) ??
          Uint8List(0);
    } on Exception {
      // The Rust signer rejects an empty signature. Never leave its callback
      // awaiting a Dart exception, including during background reconnects.
      return Uint8List(0);
    }
  }

  Future<void> delete() =>
      _channel.invokeMethod<void>('delete', {'scope': _scope});
}
