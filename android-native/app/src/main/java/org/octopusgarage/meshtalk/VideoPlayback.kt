package org.octopusgarage.meshtalk

import android.app.Application
import android.graphics.SurfaceTexture
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaDataSource
import android.media.MediaPlayer
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.view.Surface
import android.view.TextureView
import androidx.compose.runtime.*
import java.io.IOException
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CompletableDeferred
import uniffi.mesh_talk_mobile.MobileTransfer

// Own no extra file or cache. The attachment operation keeps its verified
// stream open until the decoder has released all callbacks.
internal class AttachmentVideoSource(private val handle: MobileTransfer, private val length: Long) : MediaDataSource() {
    private val closed = AtomicBoolean()

    override fun getSize(): Long = length

    override fun readAt(position: Long, buffer: ByteArray, offset: Int, size: Int): Int {
        if (closed.get()) throw IOException()
        val count = videoReadSize(position, length, buffer.size, offset, size)
        if (count <= 0) return count
        val part = try {
            handle.readRange(position.toULong(), count.toUInt())
        } catch (failure: Exception) {
            throw IOException(failure)
        }
        if (part.isEmpty() || part.size > count || closed.get()) throw IOException()
        part.copyInto(buffer, offset)
        return part.size
    }

    override fun close() {
        if (closed.compareAndSet(false, true)) handle.cancel()
    }
}

internal data class VideoPosition(val playing: Boolean, val position: Int, val duration: Int, val aspect: Float)

// The main thread owns the TextureView lifecycle and visible state. One
// short-lived looper owns the codec, focus and progress while playing.
internal class VideoPlayback(
    private val app: Application, private val source: AttachmentVideoSource,
) : TextureView.SurfaceTextureListener {
    private val main = Handler(Looper.getMainLooper())
    private val thread = HandlerThread("mesh-video").apply { start() }
    private val worker = Handler(thread.looper)
    private val stopping = AtomicBoolean()
    private val finished = CompletableDeferred<Boolean>()
    private var detached: SurfaceTexture? = null
    private var attached = false
    var position by mutableStateOf<VideoPosition?>(null)
        private set

    private var media: MediaPlayer? = null
    private var focus: AudioFocusRequest? = null
    private var released = false
    private var playing = false
    private val tick = Runnable { safely { media?.let(::publish) } }

    suspend fun awaitRelease() = finished.await()

    override fun onSurfaceTextureAvailable(texture: SurfaceTexture, width: Int, height: Int) {
        if (attached || stopping.get()) return
        attached = true
        worker.post { safely { prepare(texture) } }
    }

    override fun onSurfaceTextureDestroyed(texture: SurfaceTexture): Boolean {
        if (finished.isCompleted) return true
        // Keep the texture alive until the codec can no longer draw to it.
        detached = texture
        stop()
        return false
    }

    override fun onSurfaceTextureSizeChanged(texture: SurfaceTexture, width: Int, height: Int) = Unit
    override fun onSurfaceTextureUpdated(texture: SurfaceTexture) = Unit

    fun stop() {
        if (stopping.compareAndSet(false, true)) {
            source.close()
            worker.post { finish(true) }
        }
    }

    fun toggle() = worker.post {
        safely {
            val player = media ?: return@safely
            if (playing) {
                player.pause()
                playing = false
                dropFocus()
            } else {
                play(player)
            }
            publish(player)
        }
    }

    fun seek(milliseconds: Int) = worker.post {
        safely {
            val player = media ?: return@safely
            // A camera file can have tens of seconds between keyframes.
            // Decode to the selected frame once the user releases the slider.
            player.seekTo(milliseconds.coerceIn(0, player.duration).toLong(), MediaPlayer.SEEK_CLOSEST)
        }
    }

    private inline fun safely(action: () -> Unit) {
        if (stopping.get()) return
        try {
            action()
        } catch (_: Exception) {
            finish(false)
        }
    }

    private fun prepare(texture: SurfaceTexture) {
        val player = MediaPlayer()
        media = player
        val surface = Surface(texture)
        try {
            player.setSurface(surface)
        } finally {
            surface.release()
        }
        player.setAudioAttributes(attributes())
        player.setDataSource(source)
        player.setOnErrorListener { _, _, _ -> finish(false); true }
        player.setOnCompletionListener { finish(true) }
        player.setOnSeekCompleteListener { safely { publish(it) } }
        player.setOnPreparedListener {
            safely {
                check(it.duration > 0 && it.videoWidth > 0 && it.videoHeight > 0)
                play(it)
                publish(it)
            }
        }
        if (!stopping.get()) player.prepareAsync()
    }

    private fun attributes() = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA)
        .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE).build()

    private fun play(player: MediaPlayer) {
        val request = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
            .setAudioAttributes(attributes())
            .setOnAudioFocusChangeListener({ change -> if (change < 0) finish(true) }, worker)
            .build()
        val manager = checkNotNull(app.getSystemService(AudioManager::class.java))
        check(manager.requestAudioFocus(request) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED)
        focus = request
        if (!stopping.get()) {
            player.start()
            playing = true
        }
    }

    private fun publish(player: MediaPlayer) {
        val snapshot = VideoPosition(playing, player.currentPosition.coerceAtLeast(0), player.duration,
            player.videoWidth.toFloat() / player.videoHeight.coerceAtLeast(1))
        main.post { if (!stopping.get()) position = snapshot }
        worker.removeCallbacks(tick)
        if (playing) worker.postDelayed(tick, 500)
    }

    private fun dropFocus() {
        focus?.let { app.getSystemService(AudioManager::class.java)?.abandonAudioFocusRequest(it) }
        focus = null
    }

    private fun finish(success: Boolean) {
        if (released) return
        released = true
        val cancelled = stopping.getAndSet(true)
        worker.removeCallbacks(tick)
        source.close()
        runCatching { media?.release() }
        media = null
        runCatching { dropFocus() }
        thread.quitSafely()
        main.post {
            detached?.release()
            detached = null
            finished.complete(success || cancelled)
        }
    }
}
