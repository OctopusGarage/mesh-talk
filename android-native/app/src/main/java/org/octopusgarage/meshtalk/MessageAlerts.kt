package org.octopusgarage.meshtalk

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.SystemClock
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.Modifier
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.mesh_talk_mobile.Inbox
import uniffi.mesh_talk_mobile.MobileSession

private const val CHANNEL = "foreground_messages"
private const val NOTICE = 1
internal const val ALERT_TAP = "org.octopusgarage.meshtalk.ALERT."

internal enum class AlertMode { Off, Waiting, Enabled, Blocked }

internal class AlertConsent {
    var mode by mutableStateOf(AlertMode.Off)
        private set
    private var generation = 0L

    fun begin(): Long {
        mode = AlertMode.Waiting
        return ++generation
    }

    fun waiting(ticket: Long) = generation == ticket && mode == AlertMode.Waiting

    fun finish(ticket: Long, allowed: Boolean) {
        if (waiting(ticket)) mode = if (allowed) AlertMode.Enabled else AlertMode.Blocked
    }

    fun reset(blocked: Boolean = false) {
        ++generation
        mode = if (blocked) AlertMode.Blocked else AlertMode.Off
    }
}

// Deliberately takes no message, account, group, sender, URI or device.
internal fun messageNotification(context: Context, ticket: String? = null): Notification {
    val launch = Intent(context, MainActivity::class.java)
        .apply { if (ticket != null) action = ALERT_TAP + ticket }
        .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
    return Notification.Builder(context, CHANNEL)
        .setSmallIcon(R.drawable.ic_message_alert)
        .setContentTitle(context.getString(R.string.app_name))
        .setContentText(context.getString(R.string.message_alert_body))
        .setContentIntent(PendingIntent.getActivity(context, 0, launch, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_ONE_SHOT))
        .setVisibility(Notification.VISIBILITY_SECRET)
        .setLocalOnly(true)
        .setOnlyAlertOnce(true)
        .setAutoCancel(true)
        .setTimeoutAfter(60_000L)
        .build()
}

internal fun clearMessageNotification(context: Context) {
    try {
        context.getSystemService(NotificationManager::class.java)?.cancel(NOTICE)
    } catch (_: RuntimeException) {
        // The OS timeout also bounds a notification left by a killed process.
    }
}

internal fun Context.permitsAlerts(): Boolean {
    if (Build.VERSION.SDK_INT >= 33 &&
        checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
    ) return false
    val manager = getSystemService(NotificationManager::class.java) ?: return false
    return manager.areNotificationsEnabled() &&
        (manager.getNotificationChannel(CHANNEL)?.importance ?: NotificationManager.IMPORTANCE_NONE) >
        NotificationManager.IMPORTANCE_NONE
}

internal class MessageAlerts(
    private val app: Context,
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher,
    private val revoked: () -> Unit,
    private val connected: () -> MobileSession?,
) {
    private val consent = AlertConsent()
    private var batch = AlertBatch()
    val mode get() = consent.mode

    private var pending: String? = null

    fun tap(action: String) {
        if (mode == AlertMode.Enabled && action.startsWith(ALERT_TAP) && action.length == ALERT_TAP.length + 36) {
            pending = action.removePrefix(ALERT_TAP)
        }
    }

    fun destination(): String? {
        val ticket = pending ?: return null
        pending = null
        return batch.take(ticket, SystemClock.elapsedRealtime())
    }

    fun changeNetwork() {
        pending = null
        batch = AlertBatch()
        clearMessageNotification(app)
    }

    fun begin() = consent.begin()

    fun permissionResult(ticket: Long, granted: Boolean) {
        if (!consent.waiting(ticket)) return
        val owner = connected()
        if (!granted || owner == null) {
            consent.finish(ticket, false)
            return
        }
        scope.launch {
            val allowed = try {
                withContext(io) {
                    app.getSystemService(NotificationManager::class.java)?.createNotificationChannel(
                        NotificationChannel(CHANNEL, app.getString(R.string.message_alerts), NotificationManager.IMPORTANCE_DEFAULT)
                            .apply { lockscreenVisibility = Notification.VISIBILITY_SECRET },
                    )
                    if (!app.permitsAlerts()) return@withContext false
                    owner.setMessageAlerts(true)
                    true
                }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                false
            }
            if (connected() === owner) consent.finish(ticket, allowed)
        }
    }

    fun reset(blocked: Boolean = false) {
        val previous = mode
        consent.reset(blocked)
        pending = null
        batch = AlertBatch()
        if (previous == AlertMode.Enabled) clearMessageNotification(app)
    }

    fun disable(blocked: Boolean = false) {
        val owner = connected()
        reset(blocked)
        revoked()
        if (owner != null) scope.launch {
            try {
                withContext(io) { owner.setMessageAlerts(false) }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                // The main-thread gate is closed even if the session retired.
            }
        }
    }

    fun recheck() {
        if (mode != AlertMode.Enabled) return
        val allowed = try { app.permitsAlerts() } catch (_: RuntimeException) { false }
        if (!allowed) disable(blocked = true)
    }

    fun receive(inbox: Inbox, open: String?) {
        if (mode != AlertMode.Enabled) return
        when (batch.update(inbox.newAlerts, inbox.activeAlerts, open)) {
            AlertAction.Keep -> Unit
            AlertAction.Clear -> clearMessageNotification(app)
            AlertAction.Post -> try {
                if (app.permitsAlerts()) {
                    app.getSystemService(NotificationManager::class.java)?.notify(
                        NOTICE, messageNotification(app, batch.ticket(SystemClock.elapsedRealtime())),
                    )
                } else disable(blocked = true)
            } catch (_: RuntimeException) {
                disable(blocked = true)
            }
        }
    }
}

@Composable
internal fun MessageAlertDialog(phone: PhoneModel, close: () -> Unit) {
    val alerts = phone.alerts
    val live = phone.live
    val context = LocalContext.current
    val prompt = LocalPermissionTransition.current
    var request by remember { mutableStateOf<Long?>(null) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        prompt.end()
        request?.let { alerts.permissionResult(it, granted) }
        request = null
    }
    DisposableEffect(alerts) {
        onDispose { if (alerts.mode == AlertMode.Waiting) alerts.disable() }
    }
    val on = alerts.mode == AlertMode.Enabled
    val waiting = alerts.mode == AlertMode.Waiting
    AlertDialog(
        onDismissRequest = close,
        title = { Text(stringResource(R.string.message_alerts)) },
        text = {
            val detail = stringResource(R.string.message_alert_detail)
            val blocked = stringResource(R.string.message_alert_blocked)
            Column(Modifier.verticalScroll(rememberScrollState())) {
                Text(if (alerts.mode == AlertMode.Blocked) "$detail\n\n$blocked" else detail)
                if (on) {
                    Text(stringResource(R.string.live_detail))
                    TextButton(onClick = phone::toggleLive, enabled = live.phase != LivePhase.Starting) {
                        Text(stringResource(if (live.enabled) R.string.live_off else R.string.live_title))
                    }
                }
            }
        },
        confirmButton = {
            TextButton(enabled = !waiting, onClick = {
                if (on) {
                    alerts.disable()
                    close()
                } else {
                    val ticket = alerts.begin()
                    if (Build.VERSION.SDK_INT >= 33 &&
                        context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
                    ) {
                        request = ticket
                        try {
                            prompt.launch { launcher.launch(Manifest.permission.POST_NOTIFICATIONS) }
                        } catch (_: RuntimeException) {
                            request = null
                            alerts.permissionResult(ticket, false)
                        }
                    } else alerts.permissionResult(ticket, true)
                }
            }) { Text(stringResource(if (on) R.string.message_alert_off else R.string.message_alert_on)) }
        },
        dismissButton = { TextButton(onClick = close) { Text(stringResource(R.string.close)) } },
    )
}
