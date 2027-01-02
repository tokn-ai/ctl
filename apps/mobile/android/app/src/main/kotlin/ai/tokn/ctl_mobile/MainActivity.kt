package ai.tokn.ctl_mobile

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.view.Surface
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import io.flutter.plugin.common.StandardMethodCodec
import io.flutter.view.TextureRegistry

class MainActivity : FlutterActivity() {
  private companion object {
    const val NOTIFICATION_PERMISSION = 101
  }

  private val outputs = mutableMapOf<Int, Producer>()
  private var visible = false
  private var hosts: MethodChannel? = null
  private var keys: MethodChannel? = null
  private var channel: MethodChannel? = null
  private var terminalService: MethodChannel? = null
  private var waitingForPermission = false
  private var askedForPermission = false

  private external fun nativeSurface(id: Int, surface: Surface?): Boolean

  override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
    super.configureFlutterEngine(flutterEngine)
    System.loadLibrary("ctl_mobile")
    val messenger = flutterEngine.dartExecutor.binaryMessenger
    terminalService = MethodChannel(messenger, "ai.tokn.ctl/terminal-service")
    terminalService!!.setMethodCallHandler { call, result ->
      when (call.method) {
        TerminalService.OPEN -> {
          TerminalService.onChanged = { held -> terminalService?.invokeMethod("changed", held) }
          // Posting before the first permission grant hides the notification
          // and its release action until the service next starts.
          if (!askedForPermission && Build.VERSION.SDK_INT >= 33 &&
              checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            askedForPermission = true
            waitingForPermission = true
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), NOTIFICATION_PERMISSION)
          } else {
            sendToTerminalService(TerminalService.OPEN)
          }
        }
        TerminalService.ACQUIRE, TerminalService.RELEASE -> {
          if (TerminalService.onChanged != null) sendToTerminalService(call.method)
        }
        "close" -> stopTerminalService()
        else -> return@setMethodCallHandler result.notImplemented()
      }
      result.success(null)
    }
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
            // Pause only the GPU worker. The viewer keeps its latest frame
            // and will draw it again in onSurfaceAvailable.
            Producer(id, flutterEngine.renderer.createSurfaceProducer(
              TextureRegistry.SurfaceLifecycle.resetInBackground
            ))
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

  override fun onStart() {
    super.onStart()
    visible = true
    outputs.values.forEach { it.onSurfaceAvailable() }
  }

  override fun onStop() {
    // A foreground service can keep the process active without an Android
    // memory trim. Stop drawing while hidden even if Flutter keeps the texture.
    visible = false
    outputs.values.forEach { it.onSurfaceCleanup() }
    super.onStop()
  }

  override fun onRequestPermissionsResult(
    requestCode: Int, permissions: Array<out String>, grantResults: IntArray
  ) {
    super.onRequestPermissionsResult(requestCode, permissions, grantResults)
    if (requestCode == NOTIFICATION_PERMISSION && waitingForPermission) {
      waitingForPermission = false
      // Android still permits the service if notifications were declined.
      sendToTerminalService(TerminalService.OPEN)
    }
  }

  private fun sendToTerminalService(action: String) {
    val service = Intent(this, TerminalService::class.java).setAction(action)
    try {
      if (Build.VERSION.SDK_INT >= 26) startForegroundService(service) else startService(service)
    } catch (_: RuntimeException) {
      terminalService?.invokeMethod("changed", null)
    }
  }

  private fun stopTerminalService() {
    waitingForPermission = false
    TerminalService.onChanged = null
    stopService(Intent(this, TerminalService::class.java))
  }

  override fun cleanUpFlutterEngine(flutterEngine: FlutterEngine) {
    terminalService?.setMethodCallHandler(null)
    terminalService = null
    stopTerminalService()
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
      // Requesting another size can retire the old ImageReader immediately.
      // Join its renderer before Flutter is allowed to replace the queue.
      if (texture.width != width || texture.height != height) onSurfaceCleanup()
      texture.setSize(width, height)
      return bind()
    }

    private fun bind(): Boolean {
      if (!visible) return true
      val surface = texture.surface
      if (surface === bound && surface.isValid) return true
      if (!nativeSurface(id, surface)) return false
      bound = surface
      return true
    }

    override fun onSurfaceAvailable() { bind() }

    override fun onSurfaceCleanup() {
      if (bound != null) nativeSurface(id, null)
      bound = null
    }

    fun release() {
      texture.setCallback(null)
      onSurfaceCleanup()
      texture.release()
    }
  }
}
