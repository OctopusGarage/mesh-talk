package org.octopusgarage.meshtalk

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.IBinder

private const val CHANNEL = "call_screen_sharing"
private const val STATUS_ID = 4
private const val START = "org.octopusgarage.meshtalk.PROJECT."
private const val STOP = "org.octopusgarage.meshtalk.END_PROJECTION."

private fun captureNotice(context: Context, key: String): Notification {
    val stop = Intent(context, CallCaptureService::class.java).setAction(STOP + key)
    val action = PendingIntent.getService(context, 0, stop, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_ONE_SHOT)
    return privateNotice(context, CHANNEL, R.string.share_running)
        .setCategory(Notification.CATEGORY_SERVICE)
        .setOngoing(true)
        .setShowWhen(false)
        .setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE)
        .addAction(Notification.Action.Builder(null, context.getString(R.string.share_stop), action).build())
        .build()
}

// The token from the system picker never enters a service intent or a
// notification. Only the originating media owner can consume it once.
@android.annotation.TargetApi(34)
class CallCaptureService : Service() {
    private var attached: String? = null
    private val owner get() = (application as MeshTalkApplication).screenShare

    internal companion object {
        fun launch(app: MeshTalkApplication, key: String) {
            val manager = checkNotNull(app.getSystemService(NotificationManager::class.java))
            manager.createNotificationChannel(NotificationChannel(
                CHANNEL, app.getString(R.string.share_screen), NotificationManager.IMPORTANCE_LOW,
            ))
            checkNotNull(app.startForegroundService(Intent(app, CallCaptureService::class.java).setAction(START + key)))
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val action = intent?.action.orEmpty()
        val active = owner
        if (action.startsWith(STOP)) {
            active?.stop(action.removePrefix(STOP))
        } else if (action.startsWith(START)) {
            val key = action.removePrefix(START)
            if (active != null && active.pending(key)) {
                try {
                    startForeground(STATUS_ID, captureNotice(this, key),
                        ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION or
                            ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
                    if (active.activate(key)) attached = key
                } catch (_: RuntimeException) {
                    active.stop(key, failed = true)
                }
            }
        }
        if (attached == null || owner == null) stopSelfResult(startId)
        return START_NOT_STICKY
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        attached?.let { owner?.stop(it) }
        stopSelf()
    }

    override fun onDestroy() {
        val key = attached
        attached = null
        if (key != null) owner?.stop(key)
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }
}
