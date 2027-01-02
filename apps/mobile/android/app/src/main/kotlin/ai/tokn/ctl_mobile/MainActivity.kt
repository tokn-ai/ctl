package ai.tokn.ctl_mobile

import android.view.Surface
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import io.flutter.plugin.common.StandardMethodCodec
import io.flutter.view.TextureRegistry

class MainActivity : FlutterActivity() {
  private val outputs = mutableMapOf<Int, Producer>()
  private var hosts: MethodChannel? = null
  private var keys: MethodChannel? = null
  private var channel: MethodChannel? = null

  private external fun nativeSurface(id: Int, surface: Surface?): Boolean

  override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
    super.configureFlutterEngine(flutterEngine)
    System.loadLibrary("ctl_mobile")
    val messenger = flutterEngine.dartExecutor.binaryMessenger
    keys = MethodChannel(
      messenger, "ai.tokn.ctl/device-keys", StandardMethodCodec.INSTANCE,
      messenger.makeBackgroundTaskQueue()
    ).also { it.setMethodCallHandler(DeviceKeys()) }
    hosts = MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "ai.tokn.ctl/hosts")
    val preferences = getSharedPreferences("ctl", MODE_PRIVATE)
    hosts!!.setMethodCallHandler { call, result ->
      when (call.method) {
        "load" -> result.success(preferences.getString("hosts", null))
        "save" -> {
          preferences.edit().putString("hosts", call.arguments as String).apply()
          result.success(null)
        }
        else -> result.notImplemented()
      }
    }
    channel = MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "ai.tokn.ctl/terminal")
    channel!!.setMethodCallHandler { call, result ->
      val id = call.argument<Int>("id") ?: return@setMethodCallHandler result.error("id", "Missing viewer", null)
      when (call.method) {
        "resize" -> {
          val width = call.argument<Int>("width")!!.coerceIn(1, 8192)
          val height = call.argument<Int>("height")!!.coerceIn(1, 8192)
          val output = outputs.getOrPut(id) {
            Producer(id, flutterEngine.renderer.createSurfaceProducer())
          }
          if (output.resize(width, height)) {
            result.success(output.texture.id())
          } else {
            outputs.remove(id)?.release()
            result.error("surface", "Could not attach the terminal surface", null)
          }
        }
        "dispose" -> {
          outputs.remove(id)?.release()
          result.success(null)
        }
        else -> result.notImplemented()
      }
    }
  }

  override fun cleanUpFlutterEngine(flutterEngine: FlutterEngine) {
    keys?.setMethodCallHandler(null)
    keys = null
    hosts?.setMethodCallHandler(null)
    hosts = null
    channel?.setMethodCallHandler(null)
    channel = null
    outputs.values.forEach { it.release() }
    outputs.clear()
    super.cleanUpFlutterEngine(flutterEngine)
  }

  private inner class Producer(val id: Int, val texture: TextureRegistry.SurfaceProducer) :
      TextureRegistry.SurfaceProducer.Callback {
    var bound: Surface? = null

    init { texture.setCallback(this) }

    fun resize(width: Int, height: Int): Boolean {
      texture.setSize(width, height)
      return bind()
    }

    private fun bind(): Boolean {
      val surface = texture.surface
      if (surface === bound && surface.isValid) return true
      if (!nativeSurface(id, surface)) return false
      bound = surface
      return true
    }

    override fun onSurfaceAvailable() { bind() }

    override fun onSurfaceCleanup() {
      nativeSurface(id, null)
      bound = null
    }

    fun release() {
      texture.setCallback(null)
      onSurfaceCleanup()
      texture.release()
    }
  }
}
