package ai.tokn.ctl_mobile

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.os.Build
import android.os.PowerManager

/** Keep the viewer's heartbeats running while the terminal is open. CPU wake is opt-in. */
class TerminalService : Service() {
  companion object {
    private const val CHANNEL = "terminal"
    const val OPEN = "open"
    const val ACQUIRE = "acquire"
    const val RELEASE = "release"
    // The service and the one attached Flutter engine both run on the main thread.
    var onChanged: ((Boolean?) -> Unit)? = null
  }

  private val lock by lazy {
    getSystemService(PowerManager::class.java)
      .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "ctl:terminal")
  }

  override fun onBind(intent: Intent) = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    // A tap on a stale notification must not restart a closed terminal.
    if (intent == null || onChanged == null) {
      stopSelf()
      return START_NOT_STICKY
    }
    try {
      when (intent.action) {
        ACQUIRE -> if (!lock.isHeld) lock.acquire()
        RELEASE -> if (lock.isHeld) lock.release()
      }
      startForeground(1, notification())
      onChanged?.invoke(lock.isHeld)
    } catch (_: RuntimeException) {
      // Android can refuse a foreground service if the activity just stopped.
      onChanged?.invoke(null)
      stopSelf()
    }
    return START_NOT_STICKY
  }

  override fun onDestroy() {
    if (lock.isHeld) lock.release()
    stopForeground(STOP_FOREGROUND_REMOVE)
    onChanged?.invoke(false)
    super.onDestroy()
  }

  private fun notification(): Notification {
    val builder = if (Build.VERSION.SDK_INT >= 26) {
      val channel = NotificationChannel(
        CHANNEL, "Active terminal", NotificationManager.IMPORTANCE_LOW
      )
      getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
      Notification.Builder(this, CHANNEL)
    } else {
      @Suppress("DEPRECATION")
      Notification.Builder(this)
    }
    val open = PendingIntent.getActivity(
      this, 0, Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
      PendingIntent.FLAG_IMMUTABLE
    )
    val held = lock.isHeld
    val action = if (held) "Release wake lock" else "Acquire wake lock"
    val toggle = PendingIntent.getService(
      this, 0, Intent(this, TerminalService::class.java).setAction(if (held) RELEASE else ACQUIRE),
      PendingIntent.FLAG_IMMUTABLE
    )
    if (Build.VERSION.SDK_INT >= 31) {
      builder.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE)
    }
    return builder.setSmallIcon(R.drawable.ic_terminal)
      .setContentTitle("SSH terminal connected")
      .setContentText(if (held) "Wake lock active" else "Tap to return to your terminal")
      .setContentIntent(open)
      .setOngoing(true)
      .setOnlyAlertOnce(true)
      .addAction(Notification.Action.Builder(null, action, toggle).build())
      .build()
  }
}
