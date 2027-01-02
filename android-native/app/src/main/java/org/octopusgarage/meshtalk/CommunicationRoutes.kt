package org.octopusgarage.meshtalk

import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Handler
import java.util.concurrent.Executor
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

// Only construct this on Android 12+. All mutations, including teardown,
// run on the single media worker. Binder callbacks only request a snapshot.
@android.annotation.TargetApi(31)
internal class CommunicationRoutes(
    private val audio: AudioManager,
    private val main: Handler,
    private val worker: CoroutineScope,
    private val publish: (CallRoutes) -> Unit,
) {
    private val routes = RouteSelection()
    private val queued = AtomicBoolean()
    private var closed = false
    private var deadline: Job? = null
    private var ownsOverride = false
    private val changed = AudioManager.OnCommunicationDeviceChangedListener { invalidate() }
    private val devices = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>?) = invalidate()
        override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>?) = invalidate()
    }

    fun start() {
        runCatching { audio.registerAudioDeviceCallback(devices, main) }
        runCatching { audio.addOnCommunicationDeviceChangedListener(Executor { main.post(it) }, changed) }
        refresh()
    }

    private fun invalidate() {
        if (queued.compareAndSet(false, true)) worker.launch {
            queued.set(false)
            if (!closed) refresh()
        }
    }

    private fun AudioDeviceInfo.output(): CallOutput {
        val label = runCatching { productName.toString() }.getOrDefault("")
        return CallOutput(id, type, label.take(64).filterNot { it.isISOControl() ||
            it in '\u202a'..'\u202e' || it in '\u2066'..'\u2069' }.trim())
    }

    private fun refresh() {
        if (closed) return
        try {
            val available = audio.availableCommunicationDevices.map { it.output() }
            val current = audio.communicationDevice?.output()
            val preferred = routes.value.preferred
            routes.observe(available, current)
            if (preferred != null && routes.value.preferred == null) clearOverride()
        } catch (_: RuntimeException) {
            routes.observe(emptyList(), null)
            routes.reject()
            clearOverride()
        }
        if (routes.value.pending == null) cancelDeadline()
        publish(routes.value)
    }

    fun choose(choice: CallOutput?) {
        if (closed) return
        cancelDeadline()
        try {
            if (choice == null) {
                audio.clearCommunicationDevice()
                ownsOverride = false
                routes.automatic()
            } else {
                // Read a fresh device object. A detached output may have
                // disappeared since the list was presented.
                val target = audio.availableCommunicationDevices.firstOrNull { it.output() == choice }
                if (target != null && choice in routes.value.outputs && audio.setCommunicationDevice(target)) {
                    ownsOverride = true
                    routes.request(choice)?.let { key ->
                        deadline = worker.launch {
                            delay(30_000)
                            if (closed) return@launch
                            refresh()
                            if (routes.expire(key)) {
                                clearOverride()
                                refresh()
                            }
                        }
                    }
                } else {
                    routes.reject()
                    clearOverride()
                }
            }
        } catch (_: RuntimeException) {
            routes.reject()
            clearOverride()
        }
        refresh()
    }

    private fun cancelDeadline() {
        deadline?.cancel()
        deadline = null
    }

    private fun clearOverride() {
        if (ownsOverride) runCatching {
            audio.clearCommunicationDevice()
            ownsOverride = false
        }
    }

    fun close() {
        if (closed) return
        closed = true
        cancelDeadline()
        runCatching { audio.unregisterAudioDeviceCallback(devices) }
        runCatching { audio.removeOnCommunicationDeviceChangedListener(changed) }
        clearOverride()
    }
}
