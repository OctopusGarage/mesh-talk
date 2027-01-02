package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.FileCard

class VideoPreviewTest {
    private fun card(mime: String = "video/mp4", name: String = "capture.mp4", size: Long = 2048) =
        FileCard(name, size.toULong(), mime, false, true, true, null, true)

    @Test fun videoNeedsMatchingNameTypeBoundAndContainer() {
        val movie = "0000ftypisom".encodeToByteArray()
        assertTrue(card().previewableVideo())
        assertTrue(card(name = "TRIP.MP4").matchesVideo(movie))
        assertTrue(card("video/quicktime", "trip.mov").matchesVideo("0000moov".encodeToByteArray()))
        assertTrue(card("video/webm", "trip.webm").matchesVideo(byteArrayOf(26, 69, -33, -93)))
        assertFalse(card("video/webm", "trip.webm").matchesVideo(movie))
        assertFalse(card().matchesVideo(ByteArray(0)))
        assertFalse(card().matchesVideo("<html>bad video".encodeToByteArray()))
        assertFalse(card("video/mp4", "trip.html").previewableVideo())
        assertFalse(card("audio/mp4").previewableVideo())
        assertFalse(card(size = 0).previewableVideo())
        assertFalse(card(size = 128L * 1024 * 1024 + 1).previewableVideo())
    }

    @Test fun seekReadsAreClampedAndMalformedOffsetsCannotWrap() {
        assertEquals(0, videoReadSize(9, 12, 2, 2, 0))
        assertEquals(-1, videoReadSize(12, 12, 7, 2, 5))
        assertEquals(3, videoReadSize(9, 12, 7, 2, 5))
        assertEquals(256 * 1024, videoReadSize(0, 300000, 300000, 0, 300000))
        assertThrows(IllegalArgumentException::class.java) { videoReadSize(-1, 12, 5, 0, 2) }
        assertThrows(IllegalArgumentException::class.java) { videoReadSize(2, 12, 8, 7, Int.MAX_VALUE) }
    }
}
