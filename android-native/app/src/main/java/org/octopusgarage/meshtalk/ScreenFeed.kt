package org.octopusgarage.meshtalk

import android.app.Application
import android.content.Intent
import android.media.projection.MediaProjection
import android.view.WindowManager
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import org.webrtc.*

internal class CaptureRun(val key: String, val camera: Boolean) {
    // Revoke on the calling thread, before waiting for the serial media worker.
    val accepting = AtomicBoolean(true)
}

// This source gets exactly one system grant and never requests audio.
// Its SDK objects and the negotiated video sender belong to the call worker.
@android.annotation.TargetApi(34)
internal class ScreenFeed(
    val run: CaptureRun,
    private val resize: (ScreenFeed) -> Unit,
    private val stopped: (CaptureRun) -> Unit,
) {
    private var capturer: ScreenCapturerAndroid? = null
    private var texture: SurfaceTextureHelper? = null
    private var source: VideoSource? = null
    private var track: VideoTrack? = null
    private var pixels: SharePixels? = null
    private val latest = AtomicReference<SharePixels?>()
    private var attempted = false
    private val events = object : MediaProjection.Callback() {
        override fun onStop() {
            if (run.accepting.getAndSet(false)) stopped(run)
        }

        override fun onCapturedContentResize(width: Int, height: Int) {
            if (!run.accepting.get()) return
            val dimensions = SharePixels.fit(width, height) ?: return
            if (latest.getAndSet(dimensions) == null) resize(this@ScreenFeed)
        }
    }

    fun start(
        app: Application, data: Intent, factory: PeerConnectionFactory,
        graphics: EglBase.Context, sender: RtpSender,
    ) {
        val bounds = checkNotNull(app.getSystemService(WindowManager::class.java)).maximumWindowMetrics.bounds
        val size = checkNotNull(SharePixels.fit(bounds.width(), bounds.height()))
        val helper = checkNotNull(SurfaceTextureHelper.create("mesh-screen", graphics))
        texture = helper
        val stream = factory.createVideoSource(true)
        source = stream
        val observer = stream.capturerObserver
        val capture = ScreenCapturerAndroid(data, events)
        capturer = capture
        capture.initialize(helper, app, object : CapturerObserver by observer {
            override fun onFrameCaptured(frame: VideoFrame) {
                if (run.accepting.get()) observer.onFrameCaptured(frame)
            }
        })
        val screen = factory.createVideoTrack("presentation", stream)
        track = screen
        pixels = size
        stream.adaptOutputFormat(size.width, size.height, 15)
        check(run.accepting.get())
        attempted = true
        capture.startCapture(size.width, size.height, 15)
        check(run.accepting.get() && sender.setTrack(screen, false))
    }

    fun updateSize() {
        val next = latest.getAndSet(null) ?: return
        if (pixels == next || !run.accepting.get()) return
        pixels = next
        source?.adaptOutputFormat(next.width, next.height, 15)
        capturer?.changeCaptureFormat(next.width, next.height, 15)
    }

    fun close() {
        run.accepting.set(false)
        runCatching { track?.setEnabled(false) }
        if (attempted) runCatching { capturer?.stopCapture() }
        runCatching { capturer?.dispose() }
        runCatching { texture?.dispose() }
        runCatching { track?.dispose() }
        runCatching { source?.dispose() }
    }
}
