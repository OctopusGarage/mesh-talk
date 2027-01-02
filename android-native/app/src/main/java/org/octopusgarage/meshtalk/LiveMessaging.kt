package org.octopusgarage.meshtalk

import android.app.Application
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.os.IBinder
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

private const val STATUS = "live_messaging"
private const val RING = "incoming_calls"
private const val RUNNING_ID = 2
private const val CALL_ID = 3
private const val START = "org.octopusgarage.meshtalk.START."
private const val STOP = "org.octopusgarage.meshtalk.STOP."

internal fun privateNotice(context: Context, channel: String, text: Int): Notification.Builder {
    val launch = Intent(context, MainActivity::class.java)
        .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
    return Notification.Builder(context, channel)
        .setSmallIcon(R.drawable.ic_message_alert)
        .setContentTitle(context.getString(R.string.app_name))
        .setContentText(context.getString(text))
        .setContentIntent(PendingIntent.getActivity(context, 0, launch, PendingIntent.FLAG_IMMUTABLE))
        .setVisibility(Notification.VISIBILITY_SECRET)
        .setLocalOnly(true)
        .setOnlyAlertOnce(true)
}

internal fun liveNotification(context: Context, key: String): Notification {
    val stop = Intent(context, LiveMessagingService::class.java).setAction(STOP + key)
    val action = PendingIntent.getService(context, 0, stop, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_ONE_SHOT)
    return privateNotice(context, STATUS, R.string.live_status)
        .setCategory(Notification.CATEGORY_SERVICE)
        .setOngoing(true)
        .setShowWhen(false)
        .addAction(Notification.Action.Builder(null, context.getString(R.string.live_stop_lock), action).build())
        .apply {
            if (android.os.Build.VERSION.SDK_INT >= 31) {
                setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE)
            }
        }
        .build()
}

internal fun incomingNotification(context: Context): Notification =
    privateNotice(context, RING, R.string.call_incoming)
        .setCategory(Notification.CATEGORY_CALL)
        .setTimeoutAfter(30_000L)
        .setAutoCancel(true)
        .build()

internal fun clearCallNotification(context: Context) {
    try {
        context.getSystemService(NotificationManager::class.java)?.cancel(CALL_ID)
    } catch (_: RuntimeException) {
        // The notification also expires if the host was killed.
    }
}

// The activity's participant remains the sole owner of storage, reception
// and calls. The service can only confirm or revoke this foreground lease.
internal class LiveMessaging(private val app: Application, private val lock: () -> Unit) {
    var phase by mutableStateOf(LivePhase.Off)
        private set
    private val consent = LiveConsent { phase = it }
    val covered get() = phase == LivePhase.Covered || phase == LivePhase.Verifying
    val enabled get() = phase != LivePhase.Off
    val ready get() = phase == LivePhase.Online || covered
    var failed by mutableStateOf(false)
        private set
    var coverGeneration by mutableStateOf(0L)
        private set
    private var ringing = false

    fun allowed(): Boolean = try {
        app.permitsAlerts() && (app.getSystemService(NotificationManager::class.java)
            ?.getNotificationChannel(STATUS)?.importance ?: 0) > NotificationManager.IMPORTANCE_NONE
    } catch (_: RuntimeException) { false }

    fun start(): Boolean {
        if (enabled || app !is MeshTalkApplication || app.liveMessaging != null) return false
        try {
            val manager = app.getSystemService(NotificationManager::class.java) ?: return false
            manager.createNotificationChannels(listOf(
                NotificationChannel(STATUS, app.getString(R.string.live_title), NotificationManager.IMPORTANCE_LOW),
                NotificationChannel(RING, app.getString(R.string.call_incoming), NotificationManager.IMPORTANCE_HIGH),
            ).onEach { it.lockscreenVisibility = Notification.VISIBILITY_SECRET })
            if (!allowed()) return false
            val key = consent.request()
            app.liveMessaging = this
            val service = Intent(app, LiveMessagingService::class.java).setAction(START + key)
            if (app.startForegroundService(service) != null) return true
        } catch (_: RuntimeException) {
            // A paused activity or a revoked grant can race the explicit request.
        }
        clear()
        return false
    }

    fun pending(key: String) = phase == LivePhase.Starting && consent.lease == key
    fun promote(key: String) = consent.promote(key)

    fun cover(hasOffer: Boolean): Boolean {
        if (!allowed() || !consent.cover()) return false
        coverGeneration++
        failed = false
        incoming(hasOffer)
        return true
    }

    fun incoming(value: Boolean) {
        if (ringing == (value && covered)) return
        ringing = value && covered
        if (!ringing) return clearCallNotification(app)
        try {
            if (allowed()) app.getSystemService(NotificationManager::class.java)?.notify(CALL_ID, incomingNotification(app))
        } catch (_: RuntimeException) {
            // No media, full-screen intent or alternate alert on failure.
        }
    }

    fun verify() = consent.verify()
    fun complete(ticket: Long, valid: Boolean): Boolean {
        if (!consent.verifying(ticket)) return false
        if (consent.complete(ticket, valid)) {
            incoming(false)
            failed = false
            return true
        }
        if (phase == LivePhase.Covered) failed = true
        return false
    }

    fun ended(key: String) {
        if (consent.stop(key)) lock()
    }

    fun clear() {
        incoming(false)
        failed = false
        consent.clear()
        if (app !is MeshTalkApplication || app.liveMessaging !== this) return
        app.liveMessaging = null
        try {
            app.stopService(Intent(app, LiveMessagingService::class.java))
        } catch (_: RuntimeException) {
            // No remaining authority to receive or display anything.
        }
    }
}

class LiveMessagingService : Service() {
    private var attached: String? = null
    private val owner get() = (application as MeshTalkApplication).liveMessaging

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val action = intent?.action.orEmpty()
        val current = owner
        if (action.startsWith(STOP)) {
            current?.ended(action.removePrefix(STOP))
        } else if (action.startsWith(START)) {
            val key = action.removePrefix(START)
            if (current != null && current.pending(key)) {
                try {
                    check(current.allowed())
                    startForeground(RUNNING_ID, liveNotification(this, key))
                    if (current.promote(key)) attached = key
                } catch (_: RuntimeException) {
                    current.ended(key)
                }
            }
        }
        if (attached == null || owner == null) stopSelfResult(startId)
        return START_NOT_STICKY
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        attached?.let { owner?.ended(it) }
        stopSelf()
    }

    override fun onDestroy() {
        val key = attached
        attached = null
        stopForeground(STOP_FOREGROUND_REMOVE)
        if (key != null) owner?.ended(key)
        super.onDestroy()
    }
}
