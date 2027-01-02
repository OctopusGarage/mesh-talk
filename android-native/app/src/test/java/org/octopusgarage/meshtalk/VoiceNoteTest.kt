package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.FileCard

class VoiceNoteTest {
    private val m4a = "0000ftypM4A sample".encodeToByteArray()
    private fun card(name: String, mime: String) = FileCard(name, 128uL, mime, true, true, false, null, true)

    @Test fun aVoiceNoteRequiresAnExactBoundedEncryptedMediaCard() {
        val file = card("voice-note-60s.m4a", "audio/mp4")
        assertEquals(60, file.voiceSeconds())
        assertEquals(9, card("voice-note-9s.ogg", "audio/ogg").voiceSeconds())
        assertEquals(1, card("voice-note-1s.webm", "audio/webm").voiceSeconds())
        for (bad in listOf("voice-note.m4a", "voice-note-61s.m4a", "voice-note-1s.wav",
            "voice-note-01s.m4a", "voice-note-0s.m4a", "voice-note-2s.m4a.txt")) {
            assertNull(file.copy(name = bad).voiceSeconds())
        }
        assertNull(file.copy(mime = "text/plain").voiceSeconds())
        assertNull(file.copy(size = 0uL).voiceSeconds())
        assertNull(file.copy(size = VOICE_LIMIT.toULong() + 1uL).voiceSeconds())
        assertNull(file.copy(media = false).voiceSeconds())
        assertNull(file.copy(encrypted = false).voiceSeconds())
        assertEquals("voice-note-1s.m4a", VoiceClip.recorded(m4a, 250).name)
        assertEquals("voice-note-2s.m4a", VoiceClip.recorded(m4a, 1600).name)
        assertEquals("voice-note-60s.m4a", VoiceClip.recorded(m4a, 61000).name)
        assertThrows(IllegalArgumentException::class.java) { VoiceClip.recorded(ByteArray(16), 3000) }
    }

    @Test fun aCaptionRoundTripsAsTheExistingTrailingBoxWithoutTouchingTheTake() {
        val clip = VoiceClip.recorded(m4a, 5000)
        assertArrayEquals(m4a, clip.withCaption("   "))
        val result = clip.withCaption("  山路 🌿  ")
        assertEquals(0, result.size % 256)
        assertArrayEquals(m4a, result.copyOfRange(0, m4a.size))
        assertEquals("uuid", result.decodeToString(m4a.size + 4, m4a.size + 8))
        assertEquals("山路 🌿", voiceCaption(result, "audio/mp4"))
        assertNull(voiceCaption(result, "audio/ogg"))
        assertNull(voiceCaption(result.copyOf().also { it[m4a.size + 9]++ }, "audio/mp4"))
        assertNull(voiceCaption(result.copyOf().also { it[it.size - 5] = 7 }, "audio/mp4"))
        assertNull(voiceCaption(result.copyOf().also { it[it.size - 1] = 0 }, "audio/mp4"))
        assertNull(voiceCaption(result.copyOf().also { it[m4a.size + 24] = -1 }, "audio/mp4"))
        assertThrows(IllegalArgumentException::class.java) { clip.withCaption("a\u0000b") }
        assertThrows(IllegalArgumentException::class.java) { clip.withCaption("a".repeat(1025)) }
        assertThrows(IllegalArgumentException::class.java) {
            VoiceClip.recorded(m4a.copyOf(VOICE_LIMIT), 4000).withCaption("overflow")
        }
        assertEquals("other", voiceCaption(clip.withCaption("other"), "audio/mp4"))
    }

    @Test fun aWebmCaptionIsReadableOnlyWithItsExactHeaderTagAndBounds() {
        val sample = ByteArray(256)
        byteArrayOf(0x1a, 0x45, 0xdf.toByte(), 0xa3.toByte()).copyInto(sample)
        // A desktop WebM Void box at byte 16 with 237 bytes of payload.
        val header = "ec40ed5470d113ea034a14a87c7081df474401"
        header.chunked(2).map { it.toInt(16).toByte() }.toByteArray().copyInto(sample, 16)
        "trail".encodeToByteArray().copyInto(sample, 35)
        sample[253] = 5
        sample[255] = 240.toByte()
        assertEquals("trail", voiceCaption(sample, "audio/webm"))
        assertNull(voiceCaption(sample, "audio/mp4"))
        assertNull(voiceCaption(sample.copyOf(200), "audio/webm"))
        sample[17] = 0
        assertNull(voiceCaption(sample, "audio/webm"))
    }
}
