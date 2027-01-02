package org.octopusgarage.meshtalk

import android.Manifest
import android.app.Application
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.os.SystemClock
import kotlinx.coroutines.*
import uniffi.mesh_talk_mobile.MobileConference

// Owned by CallMedia's serial lane. A single 20 ms clock services both
// directions, without blocking device changes behind a hardware read.
internal class ConferenceAudio(
    private val app: Application, private val scope: CoroutineScope, private val room: MobileConference,
    private val audible: (ULong, Set<String>) -> Unit, private val failure: () -> Unit,
) {
    private var input: AudioRecord? = null
    private var output: AudioTrack? = null
    private var pumping: Job? = null
    var muted = false
    var revision = 0uL

    private fun format(mask: Int) = AudioFormat.Builder().setEncoding(ENCODING)
        .setSampleRate(RATE).setChannelMask(mask).build()

    fun start() {
        if (pumping != null) return
        check(app.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED)
        val receive = AudioTrack.getMinBufferSize(RATE, AudioFormat.CHANNEL_OUT_MONO, ENCODING)
        val capture = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, ENCODING)
        check(receive > 0 && capture > 0)
        val mic = AudioRecord.Builder().setAudioSource(MediaRecorder.AudioSource.VOICE_COMMUNICATION)
            .setAudioFormat(format(AudioFormat.CHANNEL_IN_MONO))
            .setBufferSizeInBytes(maxOf(capture, FRAME * 4)).build()
        input = mic
        val speaker = AudioTrack.Builder()
            .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
            .setAudioFormat(format(AudioFormat.CHANNEL_OUT_MONO))
            .setBufferSizeInBytes(maxOf(receive, FRAME * 3))
            .setTransferMode(AudioTrack.MODE_STREAM).build()
        output = speaker
        mic.startRecording()
        check(mic.recordingState == AudioRecord.RECORDSTATE_RECORDING)
        speaker.play()
        pumping = scope.launch {
            try {
                pump(mic, speaker)
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Exception) {
                failure()
            }
        }
    }

    private suspend fun pump(mic: AudioRecord, speaker: AudioTrack) {
        val frame = ByteArray(FRAME)
        var offset = 0
        var next = SystemClock.elapsedRealtime()
        var observed = emptySet<String>()
        var version = 0uL
        var tick = 0
        while (currentCoroutineContext().isActive) {
            val read = mic.read(frame, offset, FRAME - offset, AudioRecord.READ_NON_BLOCKING)
            check(read >= 0)
            if (muted) frame.fill(0)
            offset += read
            if (offset == FRAME) {
                room.capture(frame)
                frame.fill(0)
                offset = 0
            }
            val samples = room.playback()
            check(samples.size == FRAME)
            check(speaker.write(samples, 0, FRAME, AudioTrack.WRITE_NON_BLOCKING) >= 0)
            if (++tick == 20) {
                tick = 0
                val now = room.audible().toSet()
                if (version != revision || now != observed) {
                    version = revision
                    observed = now
                    audible(version, now)
                }
            }
            val now = SystemClock.elapsedRealtime()
            next = if (now - next >= 20) now + 20 else next + 20
            delay((next - now).coerceAtLeast(1))
        }
    }

    fun stop() {
        pumping?.cancel()
        pumping = null
        runCatching { input?.stop() }
        runCatching { input?.release() }
        runCatching { output?.pause() }
        runCatching { output?.flush() }
        runCatching { output?.release() }
        input = null
        output = null
    }

    private companion object {
        const val ENCODING = AudioFormat.ENCODING_PCM_16BIT
        const val RATE = 8000
        const val FRAME = 320
    }
}
