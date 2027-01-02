package org.octopusgarage.meshtalk

import java.util.UUID

internal enum class CapturePhase { Off, Asking, Granted, Starting, Live, Stopping }

// Main thread only. A picker, a foreground service and a media worker must
// all agree on the same attempt before the phone can report sharing.
internal class CapturePermit {
    var phase = CapturePhase.Off
        private set
    var key: String? = null
        private set
    var camera = false
        private set
    private var closed = false
    private var window = false
    val floating get() = window && (phase == CapturePhase.Granted || phase == CapturePhase.Starting ||
        phase == CapturePhase.Live)

    fun attach(ticket: String): Boolean {
        if (ticket != key || window || phase != CapturePhase.Asking) return false
        window = true
        return true
    }

    fun hide(ticket: String): Boolean {
        if (ticket != key || !window) return false
        window = false
        return true
    }

    fun ask(camera: Boolean): String? {
        if (closed || phase != CapturePhase.Off) return null
        this.camera = camera
        phase = CapturePhase.Asking
        return UUID.randomUUID().toString().also { key = it }
    }

    private fun advance(ticket: String, expected: CapturePhase, next: CapturePhase): Boolean {
        if (ticket != key || phase != expected) return false
        phase = next
        return true
    }

    fun grant(ticket: String) = advance(ticket, CapturePhase.Asking, CapturePhase.Granted)
    fun promote(ticket: String) = advance(ticket, CapturePhase.Granted, CapturePhase.Starting)
    fun started(ticket: String) = advance(ticket, CapturePhase.Starting, CapturePhase.Live)

    fun cancel(ticket: String): Boolean {
        if (ticket != key) return false
        when (phase) {
            CapturePhase.Asking, CapturePhase.Granted -> clear()
            CapturePhase.Starting, CapturePhase.Live -> phase = CapturePhase.Stopping
            else -> return false
        }
        return true
    }

    fun finish(ticket: String): Boolean {
        if (ticket != key || phase != CapturePhase.Stopping) return false
        clear()
        return true
    }

    private fun clear() {
        phase = CapturePhase.Off
        camera = false
        window = false
        key = null
    }

    fun close() {
        closed = true
        clear()
    }
}

internal data class SharePixels(val width: Int, val height: Int) {
    companion object {
        fun fit(width: Int, height: Int): SharePixels? {
            if (width !in 2..32768 || height !in 2..32768) return null
            val longest = maxOf(1280, width, height)
            fun scale(value: Int) = maxOf(2, value * 1280 / longest / 2 * 2)
            return SharePixels(scale(width), scale(height))
        }
    }
}
