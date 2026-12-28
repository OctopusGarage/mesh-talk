package org.octopusgarage.meshtalk

import android.app.KeyguardManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.PowerManager
import android.os.SystemClock
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

private const val RETURN_MS = 30_000L

internal data class ReturnWindow(val started: Long, val nearby: Boolean) {
    fun accepts(now: Long, unlocked: Boolean) = unlocked && now >= started && now - started < RETURN_MS
}

// The main thread owns this one-shot deadline. A stopped process can miss a
// scheduled callback, so every return rechecks elapsed time including sleep.
internal class QuickReturn(
    private val app: Context, private val scope: CoroutineScope, private val lock: () -> Unit,
) {
    private var window by mutableStateOf<ReturnWindow?>(null)
    private var timeout: Job? = null
    private var screenOff: BroadcastReceiver? = null
    val covered get() = window != null

    private fun unlocked() = try {
        app.getSystemService(PowerManager::class.java)?.isInteractive == true &&
            app.getSystemService(KeyguardManager::class.java)?.isKeyguardLocked == false
    } catch (_: RuntimeException) {
        false
    }

    fun begin(nearby: Boolean): Boolean {
        if (covered || !unlocked()) return false
        val entry = ReturnWindow(SystemClock.elapsedRealtime(), nearby)
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                if (window === entry && intent.action == Intent.ACTION_SCREEN_OFF) lock()
            }
        }
        try {
            ContextCompat.registerReceiver(app, receiver, IntentFilter(Intent.ACTION_SCREEN_OFF),
                ContextCompat.RECEIVER_NOT_EXPORTED)
        } catch (_: RuntimeException) {
            return false
        }
        screenOff = receiver
        window = entry
        if (!valid()) {
            clear()
            return false
        }
        timeout = scope.launch {
            delay(RETURN_MS)
            if (window === entry) lock()
        }
        return true
    }

    fun valid() = window?.accepts(SystemClock.elapsedRealtime(), unlocked()) == true

    fun finish(): ReturnWindow? {
        val accepted = window?.takeIf { valid() }
        clear()
        return accepted
    }

    fun clear() {
        window = null
        timeout?.cancel()
        timeout = null
        val previous = screenOff ?: return
        screenOff = null
        app.unregisterReceiver(previous)
    }
}
