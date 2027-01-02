package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.Protection

class CameraCaptureTest {
    private val target = AttachmentTarget("account", "device", "chat", "Alice")

    @Test fun onlyAnIdleOutgoingPickerMayStartTheCamera() {
        val page = AttachmentView(target)
        assertTrue(page.canCapture(target))
        assertFalse(page.canCapture(target.copy()))
        assertFalse(page.copy(target = target.copy(message = "m")).run { canCapture(this.target) })
        assertFalse(page.copy(target = target.copy(imageProtection = Protection.CLICK)).run { canCapture(this.target) })
        assertFalse(page.copy(protection = Protection.AUTHENTICATE).canCapture(target))
        assertFalse(page.copy(selected = true).canCapture(target))
        assertFalse(page.copy(busy = true).canCapture(target))
        assertFalse(page.copy(result = 1).canCapture(target))
    }

    @Test fun cameraOutputKeepsThePhotoOrFilePolicyUntilConfirmation() {
        assertTrue(CaptureKind.Photo.media)
        assertFalse(CaptureKind.Video.media)
        for (kind in CaptureKind.entries) {
            assertFalse(kind.accepts(false, 1))
            assertFalse(kind.accepts(true, 0))
            assertFalse(kind.accepts(true, -1))
            assertTrue(kind.accepts(true, kind.limit))
            assertFalse(kind.accepts(true, kind.limit + 1))
            assertTrue(kind.limit <= MAX_ATTACHMENT_BYTES)
        }
    }

    @Test fun cleanupOnlyOwnsSingleUseCaptureFiles() {
        val output = CaptureKind.Video.newName()
        assertTrue(output.endsWith(".mp4"))
        assertNotEquals(output, CaptureKind.Video.newName())
        assertTrue(cameraOutputName(output))
        assertTrue(cameraOutputName(CaptureKind.Photo.newName()))
        assertFalse(cameraOutputName("draft.jpg"))
        assertFalse(cameraOutputName("../$output"))
        assertFalse(cameraOutputName("$output.tmp"))
    }
}
