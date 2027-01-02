package org.octopusgarage.meshtalk

import android.content.Intent
import android.os.Handler
import android.os.Looper
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

// One object per live video endpoint. Picker results and service callbacks
// execute on main. Only the current call worker can change the sender.
@android.annotation.TargetApi(34)
internal class ScreenSharing(private val app: MeshTalkApplication, private val media: CallMedia) {
    private val permit = CapturePermit()
    private val main = Handler(Looper.getMainLooper())
    private var grant: Intent? = null
    private var current: CaptureRun? = null
    private var deadline: Runnable? = null
    var phase by mutableStateOf(CapturePhase.Off)
        private set
    var failed by mutableStateOf(false)
        private set
    val presenting get() = phase == CapturePhase.Starting || phase == CapturePhase.Live
    private var finishWindow: (() -> Unit)? = null
    private var hidden: (() -> Unit)? = null
    var waitingForWindow by mutableStateOf(false)
        private set
    val floating get() = permit.floating
    private val visible get() = app.callWindowStarted || floating

    fun windowStarted(ticket: String, finish: () -> Unit): Boolean {
        if (!waitingForWindow || !permit.attach(ticket)) return false
        finishWindow = finish
        allowPicker(ticket)
        return true
    }

    fun allowPicker(ticket: String) {
        if (key != ticket || !waitingForWindow) return
        cancelDeadline()
        waitingForWindow = false
    }

    fun windowStopped(ticket: String) {
        if (!permit.hide(ticket)) return
        finishWindow = null
        stop(ticket)
    }

    fun covered(lock: () -> Unit): Boolean {
        if (!floating) return false
        hidden = lock
        return true
    }

    fun uncovered() { hidden = null }

    val busy get() = phase != CapturePhase.Off
    val key get() = permit.key

    fun request(camera: Boolean): String? {
        if (app.screenShare != null || !app.callVisible) return null
        val ticket = permit.ask(camera) ?: return null
        failed = false
        app.screenShare = this
        waitingForWindow = true
        deadline = Runnable { allowPicker(ticket) }.also { main.postDelayed(it, 3_000) }
        phase = permit.phase
        return ticket
    }

    private var launched: String? = null
    fun launchOnce(ticket: String): Boolean {
        if (key != ticket || phase != CapturePhase.Asking || launched == ticket) return false
        launched = ticket
        return true
    }

    fun result(ticket: String, data: Intent?) {
        if (app.screenShare !== this || phase != CapturePhase.Asking || key != ticket) return
        if (data == null) return stop(ticket)
        if (!permit.grant(ticket)) return
        grant = data
        phase = permit.phase
        deadline = Runnable { stop(ticket, failed = true) }.also { main.postDelayed(it, 15_000) }
        resume()
    }

    fun resume() {
        if (!visible || phase != CapturePhase.Granted || app.screenShare !== this || submitted) return
        val ticket = key ?: return
        submitted = true
        try {
            CallCaptureService.launch(app, ticket)
        } catch (_: RuntimeException) {
            stop(ticket, failed = true)
        }
    }

    private var submitted = false
    fun pending(ticket: String) = phase == CapturePhase.Granted && key == ticket && submitted

    fun activate(ticket: String): Boolean {
        val data = grant ?: return false
        if (!pending(ticket) || !visible || app.screenShare !== this) {
            stop(ticket, failed = true)
            return false
        }
        if (!permit.promote(ticket)) return false
        phase = permit.phase
        grant = null
        val capture = CaptureRun(ticket, permit.camera)
        current = capture
        media.beginCapture(capture, data)
        return true
    }

    private fun cancelDeadline() {
        deadline?.let { main.removeCallbacks(it) }
        deadline = null
    }

    fun started(capture: CaptureRun) {
        if (current !== capture || !capture.accepting.get() || !permit.started(capture.key)) return
        phase = permit.phase
        cancelDeadline()
    }

    fun stop(ticket: String, failed: Boolean = false) {
        if (!permit.cancel(ticket)) return
        this.failed = failed
        phase = permit.phase
        cancelDeadline()
        val capture = current
        if (capture == null) return detach()
        capture.accepting.set(false)
        media.endCapture(capture)
    }

    fun finished(capture: CaptureRun) {
        if (current !== capture || !permit.finish(capture.key)) return
        detach()
    }

    fun close() {
        current?.accepting?.set(false)
        cancelDeadline()
        permit.close()
        detach()
    }

    private fun detach() {
        phase = permit.phase
        grant = null
        current = null
        waitingForWindow = false
        val finish = finishWindow
        finishWindow = null
        finish?.invoke()
        val suspended = hidden
        hidden = null
        if (suspended != null) main.post { if (!app.callWindowStarted) suspended() }
        if (app.screenShare !== this) return
        app.screenShare = null
        if (submitted) runCatching { app.stopService(Intent(app, CallCaptureService::class.java)) }
        launched = null
        submitted = false
    }
}
