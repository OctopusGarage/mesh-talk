package org.octopusgarage.meshtalk

import java.nio.ByteBuffer
import java.nio.ByteOrder
import org.junit.Assert.*
import org.junit.Test

class SpeechSamplesTest {
    private fun frame(count: Int, value: Int): ByteBuffer =
        ByteBuffer.allocate(count * 2).order(ByteOrder.LITTLE_ENDIAN).apply {
            repeat(count) { putShort(value.toShort()) }
            flip()
        }

    @Test fun aacChunkBoundariesDoNotChangeTheRateOrTheWeightOfASample() {
        val samples = SpeechSamples(44_100)
        repeat(43) { samples.append(frame(1024, 16_384)) }
        samples.append(frame(68, 16_384))
        assertEquals(16_000, samples.size)
        assertTrue(samples.hasSignal())
        assertArrayEquals(FloatArray(16_000) { 0.5f }, samples.audio.copyOf(samples.size), 0.0001f)
        val other = SpeechSamples(48_000)
        repeat(8_000) {
            other.append(frame(1, -16_384))
            other.append(frame(2, 8_192))
        }
        assertEquals(8000, other.size)
        assertFalse(other.hasSignal())
    }

    @Test fun silentInputIncompleteFramesAndUnboundedOutputAreRefused() {
        val samples = SpeechSamples(16_000)
        assertThrows(IllegalArgumentException::class.java) { SpeechSamples(8_000) }
        assertThrows(IllegalArgumentException::class.java) { samples.append(ByteBuffer.allocate(3)) }
        repeat(61) { samples.append(frame(16_000, 0)) }
        assertFalse(samples.hasSignal())
        assertThrows(IllegalArgumentException::class.java) { samples.append(frame(1, 1)) }
    }

    @Test fun onlyBoundedCompleteWordsCanBecomeAProposedCaption() {
        assertEquals("你好 world", speechResult(" 你好 world ".toByteArray()))
        assertEquals("🎤".repeat(512), speechResult("🎤".repeat(512).toByteArray()))
        for (invalid in listOf(" ".toByteArray(), "a\u0000b".toByteArray(),
            "🎤".repeat(513).toByteArray(), byteArrayOf(-1))) {
            assertNull(speechResult(invalid))
        }
    }
}
