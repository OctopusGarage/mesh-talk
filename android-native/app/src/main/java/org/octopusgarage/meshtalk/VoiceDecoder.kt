package org.octopusgarage.meshtalk

import android.media.AudioFormat
import android.media.MediaCodec
import android.media.MediaDataSource
import android.media.MediaExtractor
import android.media.MediaFormat
import android.os.SystemClock
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive

// Only a finished take from this phone's recorder can enter the decoder.
// Neither the encrypted attachment reader nor a file picker calls this path.
internal suspend fun decodeTake(clip: VoiceClip): SpeechSamples {
    require(clip.mime == "audio/mp4")
    val source = object : MediaDataSource() {
        override fun getSize() = clip.audio.size.toLong()
        override fun close() = Unit
        override fun readAt(position: Long, buffer: ByteArray, offset: Int, size: Int): Int {
            if (size == 0) return 0
            if (position !in 0 until getSize()) return -1
            val start = position.toInt()
            val count = minOf(size, clip.audio.size - start)
            clip.audio.copyInto(buffer, offset, start, start + count)
            return count
        }
    }
    val file = MediaExtractor()
    try {
        file.setDataSource(source)
        require(file.trackCount == 1)
        val format = file.getTrackFormat(0)
        require(format.getString(MediaFormat.KEY_MIME) == MediaFormat.MIMETYPE_AUDIO_AAC)
        require(format.getInteger(MediaFormat.KEY_CHANNEL_COUNT) == 1)
        val rate = format.getInteger(MediaFormat.KEY_SAMPLE_RATE)
        val samples = SpeechSamples(rate)
        file.selectTrack(0)
        val decoder = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_AUDIO_AAC)
        try {
            decoder.configure(format, null, null, 0)
            decoder.start()
            decoder.drainTake(file, samples, rate)
            return samples
        } finally {
            decoder.release()
        }
    } finally {
        file.release()
        source.close()
    }
}

private suspend fun MediaCodec.drainTake(file: MediaExtractor, samples: SpeechSamples, rate: Int) {
    val context = currentCoroutineContext()
    val info = MediaCodec.BufferInfo()
    var exhausted = false
    var lastProgress = SystemClock.elapsedRealtime()
    while (true) {
        context.ensureActive()
        check(SystemClock.elapsedRealtime() - lastProgress < 5_000)
        if (!exhausted) {
            val slot = dequeueInputBuffer(5_000)
            if (slot >= 0) {
                val count = file.readSampleData(checkNotNull(getInputBuffer(slot)), 0)
                if (count < 0) {
                    exhausted = true
                    queueInputBuffer(slot, 0, 0, 0, MediaCodec.BUFFER_FLAG_END_OF_STREAM)
                } else {
                    require(count > 0)
                    queueInputBuffer(slot, 0, count, file.sampleTime, 0)
                    file.advance()
                }
                lastProgress = SystemClock.elapsedRealtime()
            }
        }
        val slot = dequeueOutputBuffer(info, 5_000)
        if (slot < 0) continue
        try {
            if (info.size > 0) {
                val output = getOutputFormat(slot)
                check(output.getInteger(MediaFormat.KEY_SAMPLE_RATE) == rate)
                check(output.getInteger(MediaFormat.KEY_CHANNEL_COUNT) == 1)
                check(!output.containsKey(MediaFormat.KEY_PCM_ENCODING) ||
                    output.getInteger(MediaFormat.KEY_PCM_ENCODING) == AudioFormat.ENCODING_PCM_16BIT)
                val pcm = checkNotNull(getOutputBuffer(slot))
                check(pcm.remaining() == info.size)
                samples.append(pcm)
                lastProgress = SystemClock.elapsedRealtime()
            }
            if (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) return
        } finally {
            releaseOutputBuffer(slot, false)
        }
    }
}
