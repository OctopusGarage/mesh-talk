package org.octopusgarage.meshtalk

import android.app.Application
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaPlayer
import android.media.MediaRecorder
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.SystemClock
import androidx.compose.runtime.*
import java.io.File
import java.io.RandomAccessFile
import java.util.concurrent.atomic.AtomicBoolean

internal enum class VoiceStage { Idle, Starting, Recording, Stopping, Playing }

// One selected attachment owns both the microphone and preview. All UI
// changes run on main. Only the worker touches the codecs and file handles.
internal class VoiceAudio(private val app: Application) {
    val transcript = TakeTranscript(OfflineTranscriber(app))
    val canSend get() = take != null && stage == VoiceStage.Idle && !transcript.busy
    var stage by mutableStateOf(VoiceStage.Idle)
        private set
    var take by mutableStateOf<VoiceClip?>(null)
        private set
    var problem by mutableStateOf<Int?>(null)
        private set
    var caption by mutableStateOf("")
        private set

    fun editCaption(value: String) {
        if (take != null && value.length <= CAPTION_LIMIT && '\u0000' !in value) caption = value
    }

    private var current: AudioOperation? = null

    fun permissionDenied() { problem = R.string.voice_denied }

    fun record() {
        if (current != null || take != null) return
        val job = AudioOperation(app)
        current = job
        stage = VoiceStage.Starting
        problem = null
        job.record(
            started = { if (current === job) stage = VoiceStage.Recording },
            done = { clip ->
                if (current === job) {
                    current = null
                    stage = VoiceStage.Idle
                    take = clip
                    if (clip == null) problem = R.string.voice_error
                }
            },
        )
    }

    fun stopRecording() {
        if (stage != VoiceStage.Recording) return
        stage = VoiceStage.Stopping
        current?.stopRecording()
    }

    fun play(clip: VoiceClip) {
        if (current != null || transcript.busy) return
        val job = AudioOperation(app)
        current = job
        stage = VoiceStage.Playing
        problem = null
        job.play(clip) { success ->
            if (current === job) {
                current = null
                stage = VoiceStage.Idle
                if (!success) problem = R.string.voice_play_error
            }
        }
    }

    fun stopPlayback() {
        if (stage == VoiceStage.Playing) stop()
    }

    private fun stop() {
        current?.cancel()
        current = null
        stage = VoiceStage.Idle
    }

    fun clear() {
        transcript.clear()
        stop()
        problem = null
        caption = ""
        take = null
    }
}

private class AudioOperation(private val app: Application) {
    private val thread = HandlerThread("mesh-voice").apply { start() }
    private val worker = Handler(thread.looper)
    private val main = Handler(Looper.getMainLooper())
    private val cancelled = AtomicBoolean(false)
    private var recorder: MediaRecorder? = null
    private var player: MediaPlayer? = null
    private var focus: AudioFocusRequest? = null
    private var file: RandomAccessFile? = null
    private var startedAt = 0L
    private var result: ((VoiceClip?) -> Unit)? = null
    private var finished = false

    private fun post(action: () -> Unit) {
        main.post { if (!cancelled.get()) action() }
    }

    // Unlink the empty file before giving a descriptor to a codec. Process
    // death closes the last descriptor and cannot leave a named recording.
    private fun open(): RandomAccessFile {
        val path = File.createTempFile("take-", ".tmp", app.noBackupFilesDir)
        try {
            val descriptor = RandomAccessFile(path, "rw")
            file = descriptor
            check(path.delete())
            return descriptor
        } finally {
            if (path.exists()) path.delete()
        }
    }

    @Suppress("DEPRECATION")
    fun record(started: () -> Unit, done: (VoiceClip?) -> Unit) {
        worker.post {
            if (cancelled.get()) return@post
            result = done
            try {
                val output = open()
                val mic = if (Build.VERSION.SDK_INT >= 31) MediaRecorder(app) else MediaRecorder()
                recorder = mic
                mic.setAudioSource(MediaRecorder.AudioSource.MIC)
                mic.setOutputFormat(MediaRecorder.OutputFormat.MPEG_4)
                mic.setAudioEncoder(MediaRecorder.AudioEncoder.AAC)
                mic.setAudioChannels(1)
                mic.setAudioSamplingRate(44_100)
                mic.setAudioEncodingBitRate(64_000)
                mic.setMaxDuration(VOICE_DURATION)
                mic.setMaxFileSize(VOICE_LIMIT.toLong())
                mic.setOutputFile(output.fd)
                mic.setOnErrorListener { _, _, _ -> finishCapture(keep = false) }
                mic.setOnInfoListener { _, what, _ ->
                    when (what) {
                        MediaRecorder.MEDIA_RECORDER_INFO_MAX_DURATION_REACHED -> finishCapture(true, automatic = true)
                        MediaRecorder.MEDIA_RECORDER_INFO_MAX_FILESIZE_REACHED -> finishCapture(keep = false)
                    }
                }
                mic.prepare()
                if (cancelled.get()) return@post
                mic.start()
                startedAt = SystemClock.elapsedRealtime()
                post(started)
            } catch (_: Exception) {
                finishCapture(keep = false)
            }
        }
    }

    fun stopRecording() {
        worker.post { finishCapture(keep = true) }
    }

    private fun finishCapture(keep: Boolean, automatic: Boolean = false) {
        if (finished) return
        val elapsed = SystemClock.elapsedRealtime() - startedAt
        val clip = try {
            if (!keep || cancelled.get()) null else {
                try {
                    checkNotNull(recorder).stop()
                } catch (error: RuntimeException) {
                    if (!automatic) throw error
                }
                recorder?.release()
                recorder = null
                val output = checkNotNull(file)
                val length = output.length()
                check(length in 8L..VOICE_LIMIT.toLong())
                val bytes = ByteArray(length.toInt())
                output.seek(0)
                output.readFully(bytes)
                VoiceClip.recorded(bytes, elapsed)
            }
        } catch (_: Exception) {
            null
        }
        val done = result
        release()
        post { done?.invoke(clip) }
    }

    fun play(clip: VoiceClip, done: (Boolean) -> Unit) {
        worker.post {
            fun finish(success: Boolean) {
                if (finished) return
                release()
                post { done(success) }
            }
            if (cancelled.get()) return@post
            try {
                val audio = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build()
                val request = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
                    .setAudioAttributes(audio)
                    .setOnAudioFocusChangeListener({ change -> if (change < 0) finish(true) }, worker)
                    .build()
                val input = open()
                input.write(clip.audio)
                input.seek(0)
                val media = MediaPlayer()
                player = media
                media.setAudioAttributes(audio)
                media.setDataSource(input.fd)
                media.setOnErrorListener { _, _, _ -> finish(false); true }
                media.setOnCompletionListener { finish(true) }
                media.setOnPreparedListener {
                    if (!finished && !cancelled.get()) {
                        try {
                            check(it.duration in 1..(VOICE_DURATION + 1000))
                            val manager = checkNotNull(app.getSystemService(AudioManager::class.java))
                            check(manager.requestAudioFocus(request) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED)
                            focus = request
                            if (!cancelled.get()) it.start()
                        } catch (_: RuntimeException) {
                            finish(false)
                        }
                    }
                }
                media.prepareAsync()
                worker.postDelayed({ finish(false) }, VOICE_DURATION + 10_000L)
            } catch (_: Exception) {
                finish(false)
            }
        }
    }

    fun cancel() {
        if (cancelled.compareAndSet(false, true)) worker.post { release() }
    }

    private fun release() {
        if (finished) return
        finished = true
        result = null
        try { recorder?.release() } catch (_: RuntimeException) {}
        try { player?.release() } catch (_: RuntimeException) {}
        focus?.let {
            try { app.getSystemService(AudioManager::class.java)?.abandonAudioFocusRequest(it) }
            catch (_: RuntimeException) {}
        }
        try { file?.close() } catch (_: java.io.IOException) {}
        thread.quitSafely()
    }
}
