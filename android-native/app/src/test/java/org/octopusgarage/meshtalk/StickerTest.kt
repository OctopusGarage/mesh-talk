package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.Protection

class StickerTest {
    @Test fun frameTimingAndStraightAlphaColorAreBounded() {
        assertEquals(40L, stickerDelay(0u))
        assertEquals(120L, stickerDelay(120u))
        assertEquals(1000L, stickerDelay(UInt.MAX_VALUE))
        assertArrayEquals(
            intArrayOf(0x807fcc55.toInt(), 0xffff0000.toInt()),
            stickerPixels(2, 1, byteArrayOf(127, -52, 85, -128, -1, 0, 0, -1)),
        )
        assertThrows(IllegalArgumentException::class.java) { stickerPixels(97, 1, ByteArray(388)) }
        assertThrows(IllegalArgumentException::class.java) { stickerPixels(1, 1, ByteArray(3)) }
        assertThrows(IllegalArgumentException::class.java) { stickerPixels(0, 1, byteArrayOf()) }
    }

    @Test fun selectedArtworkMatchesTheSharedMediaFixture() {
        val image = "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63f8cfc0f01f00050001ff89993d1d0000000049454e44ae426082"
            .chunked(2).map { it.toInt(16).toByte() }.toByteArray()
        val marker = stickerName(image, "image/png", "  早安  ")
        assertTrue(marker.startsWith("mt-sticker-v2-") && marker.endsWith(".png"))
        val encoded = marker.removePrefix("mt-sticker-v2-").removeSuffix(".png")
        assertFalse(encoded.contains('='))
        assertEquals(
            "image:4ff6ab670a58c14270e034e2090d9a432caa263a14e0a25785386b0c12f880b5\n🖼️\n早安",
            java.util.Base64.getUrlDecoder().decode(encoded).decodeToString(),
        )
        assertTrue(stickerName(image, "image/png", "").startsWith("mt-sticker-v1-"))
        assertEquals(marker, stickerName(image, "image/png", "早安"))
        assertNotEquals(marker, stickerName(image, "image/png", "晚安"))
        assertTrue(stickerName(image, "image/png", "早".repeat(24)).length <= 255)
    }

    @Test fun doNotRelabelAnArbitraryFileOrUseMisleadingText() {
        assertFalse(validStickerLabel("a\u202Eb"))
        assertFalse(validStickerLabel("new\nline"))
        assertFalse(documentName("mt-sticker-v1-test.png").startsWith("mt-sticker-"))
        assertFalse(validStickerLabel("a".repeat(81)))
        assertFalse(validStickerLabel("🌿".repeat(21)))
        assertFalse(validStickerLabel("\ud800"))
        assertTrue(validStickerLabel("☀️ Good morning"))
        assertThrows(IllegalArgumentException::class.java) { stickerName(byteArrayOf(1, 2, 3), "image/heic", "example") }
    }

    @Test fun neverCombineStickersWithProtectionOrBypassTheByteLimit() {
        val target = AttachmentTarget("a", "d", "peer", "Alice")
        val chosen = AttachmentView(target, selected = true, media = true, sticker = StickerDraft(), bytes = MAX_STICKER_BYTES)
        assertTrue(chosen.canConfirm)
        assertFalse(chosen.copy(bytes = MAX_STICKER_BYTES + 1).canConfirm)
        assertFalse(chosen.copy(media = false).canConfirm)
        assertFalse(chosen.copy(target = target.copy(message = "m")).canConfirm)
        assertFalse(chosen.copy(protection = Protection.AUTHENTICATE).canConfirm)
        assertFalse(chosen.copy(target = target.copy(imageProtection = Protection.AUTHENTICATE)).canConfirm)
        assertFalse(chosen.copy(sticker = StickerDraft("bad\n")).canConfirm)
        assertTrue(chosen.copy(sticker = null, bytes = MAX_STICKER_BYTES + 1).canConfirm)
    }

    @Test fun rapidEditsBelongToOneStickerSelection() {
        val target = AttachmentTarget("a", "d", "peer", "Alice")
        val draft = StickerDraft()
        val chosen = AttachmentView(target, selected = true, media = true, sticker = draft)
        // Multiple callbacks can arrive from the same field before recomposition.
        val updated = chosen.editSticker(draft, "Or").editSticker(draft, "OrchidSun")
        assertEquals("OrchidSun", updated.sticker?.label)
        val shortened = updated.editSticker(draft, "Orchid")
        assertEquals("Orchid", shortened.sticker?.label)
        assertSame(shortened, shortened.editSticker(draft, "x".repeat(81)))
        for (retired in listOf(
            shortened.copy(busy = true), shortened.copy(result = 1), shortened.copy(sticker = null),
            shortened.copy(sticker = StickerDraft()), shortened.copy(protection = Protection.AUTHENTICATE),
        )) assertSame(retired, retired.editSticker(draft, "late"))
    }
}
