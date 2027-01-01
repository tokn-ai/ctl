package ai.tokn.ctl_mobile

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.math.BigInteger
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.MessageDigest
import java.security.PrivateKey
import java.security.Signature
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec

/** One key per pinned SSH login. The private key never leaves Android Keystore. */
class DeviceKeys : MethodChannel.MethodCallHandler {
  private val store by lazy { KeyStore.getInstance("AndroidKeyStore").apply { load(null) } }

  override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
    val scope = call.argument<String>("scope")
      ?: return result.error("key", "Missing SSH login", null)
    try {
      val digest = MessageDigest.getInstance("SHA-256").digest(scope.toByteArray())
      val alias = "ai.tokn.ctl.ssh." + Base64.encodeToString(digest, Base64.NO_WRAP or Base64.URL_SAFE)
      when (call.method) {
        "create", "load" -> {
          if (call.method == "create" && !store.containsAlias(alias)) create(alias)
          val key = store.getCertificate(alias)?.publicKey as? ECPublicKey
          result.success(key?.let {
            byteArrayOf(4) + coordinate(it.w.affineX) + coordinate(it.w.affineY)
          })
        }
        "sign" -> {
          val signer = Signature.getInstance("SHA256withECDSA")
          signer.initSign(store.getKey(alias, null) as PrivateKey)
          signer.update(requireNotNull(call.argument<ByteArray>("message")))
          result.success(signer.sign())
        }
        "delete" -> {
          store.deleteEntry(alias)
          result.success(null)
        }
        else -> result.notImplemented()
      }
    } catch (_: Exception) {
      result.error("key", "Could not access the device SSH key. Unlock the device and try again.", null)
    }
  }

  private fun create(alias: String) {
    val generator = KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, "AndroidKeyStore")
    generator.initialize(
      KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_SIGN)
        .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
        .setDigests(KeyProperties.DIGEST_SHA256)
        .build()
    )
    generator.generateKeyPair()
  }

  // BigInteger adds a sign byte to some coordinates and omits leading zeros.
  private fun coordinate(value: BigInteger): ByteArray {
    val bytes = value.toByteArray()
    val count = minOf(32, bytes.size)
    return bytes.copyInto(ByteArray(32), 32 - count, bytes.size - count)
  }
}
