import CryptoKit
import Flutter
import Foundation
import Security

enum DeviceKeys {
  static func handle(_ call: FlutterMethodCall, result: @escaping FlutterResult) {
    guard let arguments = call.arguments as? [String: Any],
          let scope = arguments["scope"] as? String else {
      result(FlutterError(code: "key", message: "Missing SSH login", details: nil))
      return
    }
    let tag = Data("ai.tokn.ctl.ssh.".utf8) + Data(SHA256.hash(data: Data(scope.utf8)))
    var query: [String: Any] = [
      kSecClass as String: kSecClassKey,
      kSecAttrKeyClass as String: kSecAttrKeyClassPrivate,
      kSecAttrKeyType as String: kSecAttrKeyTypeECSECPrimeRandom,
      kSecAttrApplicationTag as String: tag,
    ]
    let failure = FlutterError(
      code: "key", message: "Could not access the device SSH key. Unlock the device and try again.",
      details: nil
    )
    if call.method == "delete" {
      let status = SecItemDelete(query as CFDictionary)
      result(status == errSecSuccess || status == errSecItemNotFound ? nil : failure)
      return
    }
    query[kSecReturnRef as String] = true
    var item: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &item)
    let key: SecKey
    if status == errSecSuccess, let item = item {
      key = item as! SecKey
    } else if status == errSecItemNotFound && call.method == "create",
              let created = create(tag: tag) {
      key = created
    } else {
      result(status == errSecItemNotFound && call.method == "load" ? nil : failure)
      return
    }
    switch call.method {
    case "create", "load":
      guard let publicKey = SecKeyCopyPublicKey(key),
            let point = SecKeyCopyExternalRepresentation(publicKey, nil) else {
        result(failure)
        return
      }
      result(FlutterStandardTypedData(bytes: point as Data))
    case "sign":
      guard let message = arguments["message"] as? FlutterStandardTypedData,
            let signature = SecKeyCreateSignature(
              key, .ecdsaSignatureMessageX962SHA256, message.data as CFData, nil
            ) else {
        result(failure)
        return
      }
      result(FlutterStandardTypedData(bytes: signature as Data))
    default:
      result(FlutterMethodNotImplemented)
    }
  }

  private static func create(tag: Data) -> SecKey? {
    var attributes: [String: Any] = [
      kSecAttrKeyType as String: kSecAttrKeyTypeECSECPrimeRandom,
      kSecAttrKeySizeInBits as String: 256,
    ]
    var storage: [String: Any] = [
      kSecAttrIsPermanent as String: true,
      kSecAttrApplicationTag as String: tag,
    ]
    if SecureEnclave.isAvailable {
      guard let access = SecAccessControlCreateWithFlags(
        nil, kSecAttrAccessibleWhenUnlockedThisDeviceOnly, .privateKeyUsage, nil
      ) else { return nil }
      attributes[kSecAttrTokenID as String] = kSecAttrTokenIDSecureEnclave
      storage[kSecAttrAccessControl as String] = access
    } else {
      storage[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
    }
    attributes[kSecPrivateKeyAttrs as String] = storage
    return SecKeyCreateRandomKey(attributes as CFDictionary, nil)
  }
}
