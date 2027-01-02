package org.octopusgarage.meshtalk

import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.CharacterCodingException
import kotlin.math.abs

// The recorder emits mono AAC. Integrate PCM over each 16 kHz sample
// interval, including the fraction carried across decoder buffers.
internal class SpeechSamples(private val rate: Int) {
    init { require(rate in 16_000..48_000) }

    // One extra second accommodates AAC padding at the 60 second cutoff.
    val audio = FloatArray(16_000 * (VOICE_DURATION / 1000 + 1))
    var size = 0
        private set
    private var remaining = rate
    private var sum = 0L
    private var audible = 0

    fun append(bytes: ByteBuffer) {
        require(bytes.remaining() % 2 == 0)
        val source = bytes.order(ByteOrder.LITTLE_ENDIAN).asShortBuffer()
        while (source.hasRemaining()) {
            val sample = source.get().toLong()
            val part = minOf(16_000, remaining)
            sum += sample * part
            remaining -= part
            if (remaining == 0) {
                require(size < audio.size)
                val value = sum / (rate * 32768f)
                audio[size++] = value
                if (abs(value) >= 0.005f) audible++
                remaining = rate - (16_000 - part)
                sum = sample * (16_000 - part)
            }
        }
    }

    fun hasSignal() = size >= 4000 && audible >= 160
}

internal fun speechResult(bytes: ByteArray): String? {
    if (bytes.size !in 1..CAPTION_LIMIT * 4) return null
    return try {
        bytes.decodeToString(throwOnInvalidSequence = true).trim().takeIf {
            it.isNotEmpty() && it.length <= CAPTION_LIMIT && '\u0000' !in it
        }
    } catch (_: CharacterCodingException) {
        null
    }
}
